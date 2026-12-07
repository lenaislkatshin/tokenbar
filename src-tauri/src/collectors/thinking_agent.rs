//! Grok Build、Kimi Code 与 MiniMax Code 共用的标准化记录与聚合。
//! 三家都按“模型 × 思考强度”记录用量，专项明细结构完全一致；其中 Kimi Code 与 MiniMax Code 额外采集纯解码耗时与 TTFT。

use super::common::{
    build_ranked_index, compute_active_minutes, day_offset, fallback_session_title, find_first_day,
    round1, round2, round4, top_key_stable, valid_agg_duration_ms, valid_ttft_ms,
};
use super::UnifiedEvent;
use crate::models::{ThinkingAgentDetail, ThinkingSessionRow, ThinkingUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{Local, NaiveDate, TimeZone, Timelike};
use std::collections::{BTreeMap, HashMap, HashSet};

/// 会话缺少思考强度记录时的显示名
const UNRECORDED_THINKING: &str = "未记录";

#[derive(Debug, Clone)]
pub struct AgentSession {
    pub id: String,
    pub project: String,
    pub title: String,
    pub start_ts_ms: i64,
}

/// 一条用量记录：Kimi Code 与 MiniMax Code 每条对应一次计费请求，
/// Grok Build 每条对应一轮提问内同一模型的全部请求
#[derive(Debug, Clone)]
pub struct AgentRequest {
    pub session_id: String,
    /// 本条记录包含的计费请求数
    pub requests: u64,
    pub ts_ms: i64,
    pub project: String,
    pub model: String,
    pub thinking: String,
    pub inp: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub e2e_ms: Option<u64>,
    pub decode_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct AgentPrompt {
    pub session_id: String,
    pub ts_ms: i64,
    pub project: String,
}

#[derive(Debug, Clone)]
pub struct AgentToolCall {
    pub session_id: String,
    pub ts_ms: i64,
    pub name: String,
}

#[derive(Debug, Clone, Copy)]
pub enum AgentEventKind {
    Compaction,
    Abort,
    Error,
}

#[derive(Debug, Clone)]
pub struct AgentEvent {
    pub ts_ms: i64,
    pub kind: AgentEventKind,
}

/// 采集器解析出的原始记录；Grok Build 与 Kimi Code 每个会话目录一份，MiniMax Code 整个数据库一份
#[derive(Debug, Clone, Default)]
pub struct AgentRecords {
    pub sessions: Vec<AgentSession>,
    pub requests: Vec<AgentRequest>,
    pub prompts: Vec<AgentPrompt>,
    pub tools: Vec<AgentToolCall>,
    pub events: Vec<AgentEvent>,
    /// `(秒级时间戳, 项目, 会话 ID)`，用于计算活跃时长
    pub activities: Vec<(i64, String, String)>,
}

/// 平台差异：计价函数、工具分类与无会话归属时的回退项目名
pub struct ThinkingAgentSpec {
    pub platform: &'static str,
    pub orphan_project: &'static str,
    pub cost: fn(&PricingTable, &AgentRequest) -> Option<CostBreakdown>,
    pub tool_category: fn(&str) -> &'static str,
}

pub struct ThinkingAgentAggregate {
    pub events: Vec<UnifiedEvent>,
    pub detail: ThinkingAgentDetail,
    pub unpriced: BTreeMap<String, u64>,
}

#[derive(Default)]
struct UsageBucket {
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
    cache_saved: f64,
    tps_out: u64,
    tps_ms: u64,
    dec_out: u64,
    dec_ms: u64,
    ttft_ms: u64,
    ttft_n: u64,
}

struct SessAcc {
    id: String,
    project: String,
    title: String,
    start_ts: i64,
    prompts: u64,
    reqs: u64,
    tools: u64,
    inp: u64,
    cr: u64,
    cw: u64,
    out: u64,
    cost: f64,
    models: HashMap<String, u64>,
    thinkings: HashMap<String, u64>,
}

impl SessAcc {
    fn new(id: &str, project: &str, title: &str, start_ts_ms: i64) -> Self {
        Self {
            id: id.to_string(),
            project: project.to_string(),
            title: title.to_string(),
            start_ts: start_ts_ms.div_euclid(1000),
            prompts: 0,
            reqs: 0,
            tools: 0,
            inp: 0,
            cr: 0,
            cw: 0,
            out: 0,
            cost: 0.0,
            models: HashMap::new(),
            thinkings: HashMap::new(),
        }
    }
}

pub fn aggregate<'a>(
    spec: &ThinkingAgentSpec,
    records: impl IntoIterator<Item = &'a AgentRecords>,
    pricing: &PricingTable,
    today: NaiveDate,
) -> ThinkingAgentAggregate {
    let records: Vec<&AgentRecords> = records.into_iter().collect();

    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut unified_events: Vec<UnifiedEvent> = Vec::new();
    let mut usage_map: HashMap<(String, u32, String, String, String), UsageBucket> = HashMap::new();
    let mut prompts_map: HashMap<(String, u32, String), u64> = HashMap::new();
    let mut tools_map: HashMap<(String, String, String), u64> = HashMap::new();
    let mut events_map: HashMap<String, (u64, u64, u64)> = HashMap::new();
    let mut session_days: HashSet<(String, String)> = HashSet::new();
    let mut activities: Vec<(i64, String, String)> = Vec::new();

    // 先登记所有已知会话，工具调用据此归属项目
    let mut sessions: HashMap<String, SessAcc> = HashMap::new();
    for r in &records {
        activities.extend(r.activities.iter().cloned());
        for s in &r.sessions {
            sessions
                .entry(s.id.clone())
                .or_insert_with(|| SessAcc::new(&s.id, &s.project, &s.title, s.start_ts_ms));
        }
    }

    for p in records.iter().flat_map(|r| &r.prompts) {
        let Some(dt) = Local.timestamp_millis_opt(p.ts_ms).single() else {
            continue;
        };
        let day_str = dt.format("%Y-%m-%d").to_string();
        *prompts_map
            .entry((day_str.clone(), dt.hour(), p.project.clone()))
            .or_insert(0) += 1;
        session_days.insert((day_str, p.session_id.clone()));
        sessions
            .entry(p.session_id.clone())
            .or_insert_with(|| SessAcc::new(&p.session_id, &p.project, "", p.ts_ms))
            .prompts += 1;
    }

    for t in records.iter().flat_map(|r| &r.tools) {
        let Some(dt) = Local.timestamp_millis_opt(t.ts_ms).single() else {
            continue;
        };
        let day_str = dt.format("%Y-%m-%d").to_string();
        let proj = sessions
            .get(&t.session_id)
            .map(|s| s.project.clone())
            .unwrap_or_else(|| spec.orphan_project.to_string());
        *tools_map
            .entry((day_str, proj, t.name.clone()))
            .or_insert(0) += 1;
        if let Some(s) = sessions.get_mut(&t.session_id) {
            s.tools += 1;
        }
    }

    for ev in records.iter().flat_map(|r| &r.events) {
        let Some(dt) = Local.timestamp_millis_opt(ev.ts_ms).single() else {
            continue;
        };
        let entry = events_map
            .entry(dt.format("%Y-%m-%d").to_string())
            .or_insert((0, 0, 0));
        match ev.kind {
            AgentEventKind::Compaction => entry.0 += 1,
            AgentEventKind::Abort => entry.1 += 1,
            AgentEventKind::Error => entry.2 += 1,
        }
    }

    for a in records.iter().flat_map(|r| &r.requests) {
        let Some(dt) = Local.timestamp_millis_opt(a.ts_ms).single() else {
            continue;
        };
        let day_str = dt.format("%Y-%m-%d").to_string();
        session_days.insert((day_str.clone(), a.session_id.clone()));

        let cb = match (spec.cost)(pricing, a) {
            Some(b) => b,
            None => {
                *unpriced.entry(a.model.clone()).or_insert(0) += a.requests;
                CostBreakdown::default()
            }
        };
        let cost = cb.total();

        let b = usage_map
            .entry((
                day_str.clone(),
                dt.hour(),
                a.project.clone(),
                a.model.clone(),
                a.thinking.clone(),
            ))
            .or_default();
        b.n += a.requests;
        b.inp += a.inp;
        b.cr += a.cache_read;
        b.cw += a.cache_write;
        b.out += a.output;
        b.cost += cost;
        b.ci += cb.c_in;
        b.ccr += cb.c_cr;
        b.ccw += cb.c_cw;
        b.co += cb.c_out;
        b.cache_saved += cb.cache_saved;
        if let Some(ms) = valid_agg_duration_ms(a.output, a.e2e_ms) {
            b.tps_out += a.output;
            b.tps_ms += ms;
        }
        if let Some(ms) = valid_agg_duration_ms(a.output, a.decode_ms) {
            b.dec_out += a.output;
            b.dec_ms += ms;
        }
        if let Some(ms) = valid_ttft_ms(a.ttft_ms) {
            b.ttft_ms += ms;
            b.ttft_n += 1;
        }

        let s = sessions
            .entry(a.session_id.clone())
            .or_insert_with(|| SessAcc::new(&a.session_id, &a.project, "", a.ts_ms));
        s.reqs += a.requests;
        s.inp += a.inp;
        s.cr += a.cache_read;
        s.cw += a.cache_write;
        s.out += a.output;
        s.cost += cost;
        *s.models.entry(a.model.clone()).or_insert(0) += a.requests;
        *s.thinkings.entry(a.thinking.clone()).or_insert(0) += a.requests;

        unified_events.push(UnifiedEvent {
            platform: spec.platform,
            requests: a.requests,
            session: a.session_id.clone(),
            project: a.project.clone(),
            session_title: fallback_session_title(&s.title, &s.id),
            ts_ms: a.ts_ms,
            date: day_str,
            model: a.model.clone(),
            effort: a.thinking.clone(),
            input: a.inp,
            cache_read: a.cache_read,
            cache_write: a.cache_write,
            output: a.output,
            cost,
            ci: cb.c_in,
            ccr: cb.c_cr,
            ccw: cb.c_cw,
            co: cb.c_out,
            e2e_ms: a.e2e_ms,
            decode_ms: a.decode_ms,
            ttft_ms: a.ttft_ms,
        });
    }

    let active_stats = compute_active_minutes(&mut activities);

    let mut valid_sessions: Vec<SessAcc> = sessions
        .into_values()
        .filter(|s| s.reqs > 0 || s.prompts > 0)
        .collect();
    valid_sessions.sort_by(|a, b| a.start_ts.cmp(&b.start_ts).then_with(|| a.id.cmp(&b.id)));

    let first_day = find_first_day(
        today,
        usage_map
            .keys()
            .map(|k| k.0.as_str())
            .chain(prompts_map.keys().map(|k| k.0.as_str()))
            .chain(tools_map.keys().map(|k| k.0.as_str()))
            .chain(events_map.keys().map(String::as_str)),
    );

    let mut proj_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, proj, _, _), b) in &usage_map {
        *proj_score.entry(proj.clone()).or_insert(0) += b.inp + b.cr + b.cw + b.out;
    }
    for s in &valid_sessions {
        proj_score.entry(s.project.clone()).or_insert(0);
    }
    for (_, _, proj) in prompts_map.keys().chain(active_stats.by_slot.keys()) {
        proj_score.entry(proj.clone()).or_insert(0);
    }
    for (_, proj, _) in tools_map.keys() {
        proj_score.entry(proj.clone()).or_insert(0);
    }
    let (projects, proj_i) = build_ranked_index(proj_score);

    let mut model_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, _, m, _), b) in &usage_map {
        *model_score.entry(m.clone()).or_insert(0) += b.inp + b.cr + b.cw + b.out;
    }
    let (models, model_i) = build_ranked_index(model_score);

    let mut think_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, _, _, th), b) in &usage_map {
        *think_score.entry(th.clone()).or_insert(0) += b.inp + b.cr + b.cw + b.out;
    }
    for s in &valid_sessions {
        for th in s.thinkings.keys() {
            think_score.entry(th.clone()).or_insert(0);
        }
    }
    if think_score.is_empty() {
        think_score.insert(UNRECORDED_THINKING.into(), 0);
    }
    let (thinkings, think_i) = build_ranked_index(think_score);

    let mut tool_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, t), cnt) in &tools_map {
        *tool_score.entry(t.clone()).or_insert(0) += *cnt;
    }
    let (tools, tool_i) = build_ranked_index(tool_score);

    let sess_i: HashMap<String, usize> = valid_sessions
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();

    let usage_rows = usage_map
        .into_iter()
        .map(|((d, hr, proj, m, th), b)| {
            ThinkingUsageRow(
                day_offset(first_day, &d),
                hr,
                proj_i[&proj],
                model_i[&m],
                think_i[&th],
                b.n,
                b.inp,
                b.cr,
                b.cw,
                b.out,
                round4(b.cost),
                round4(b.ci),
                round4(b.ccr),
                round4(b.ccw),
                round4(b.co),
                round4(b.cache_saved),
                b.tps_out,
                b.tps_ms,
                b.dec_out,
                b.dec_ms,
                b.ttft_ms,
                b.ttft_n,
            )
        })
        .collect();

    let prompt_rows = prompts_map
        .into_iter()
        .filter_map(|((d, hr, proj), cnt)| {
            Some((day_offset(first_day, &d), hr, *proj_i.get(&proj)?, cnt))
        })
        .collect();

    let active_rows = active_stats
        .by_slot
        .into_iter()
        .filter_map(|((d, hr, proj), mins)| {
            Some((
                day_offset(first_day, &d),
                hr,
                *proj_i.get(&proj)?,
                round2(mins),
            ))
        })
        .collect();

    let tool_rows = tools_map
        .into_iter()
        .filter_map(|((d, proj, t), cnt)| {
            Some((
                day_offset(first_day, &d),
                *proj_i.get(&proj)?,
                *tool_i.get(&t)?,
                cnt,
            ))
        })
        .collect();

    let event_rows = events_map
        .into_iter()
        .map(|(d, (compactions, aborts, errors))| {
            (day_offset(first_day, &d), compactions, aborts, errors)
        })
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, sid)| Some((day_offset(first_day, &d), *sess_i.get(&sid)?)))
        .collect();

    let session_rows = valid_sessions
        .into_iter()
        .map(|s| {
            let dt = Local
                .timestamp_opt(s.start_ts, 0)
                .single()
                .unwrap_or_else(Local::now);
            let top_model = top_key_stable(&s.models)
                .and_then(|m| model_i.get(m).copied())
                .map(|i| i as i64)
                .unwrap_or(-1);
            let top_think = top_key_stable(&s.thinkings)
                .and_then(|t| think_i.get(t).copied())
                .unwrap_or(0);
            let title = fallback_session_title(&s.title, &s.id);
            ThinkingSessionRow {
                proj_idx: proj_i[&s.project],
                day_idx: day_offset(first_day, &dt.format("%Y-%m-%d").to_string()),
                hour: dt.hour(),
                minute: dt.minute(),
                prompts: s.prompts,
                active_min: round1(*active_stats.by_session.get(&s.id).unwrap_or(&0.0)),
                reqs: s.reqs,
                tools: s.tools,
                r#in: s.inp,
                cr: s.cr,
                cw: s.cw,
                out: s.out,
                cost: round4(s.cost),
                top_model_idx: top_model,
                top_think_idx: top_think,
                id: s.id,
                title,
            }
        })
        .collect();

    ThinkingAgentAggregate {
        events: unified_events,
        detail: ThinkingAgentDetail {
            first_day: first_day.format("%Y-%m-%d").to_string(),
            today: today.format("%Y-%m-%d").to_string(),
            day_count: (today - first_day).num_days() + 1,
            projects,
            models,
            thinkings,
            tools: tools
                .into_iter()
                .map(|t| {
                    let cat = (spec.tool_category)(&t).to_string();
                    (t, cat)
                })
                .collect(),
            usage: usage_rows,
            prompts: prompt_rows,
            active: active_rows,
            tool_calls: tool_rows,
            events: event_rows,
            session_days: session_day_rows,
            sessions: session_rows,
        },
        unpriced,
    }
}
