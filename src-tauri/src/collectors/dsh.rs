use super::common::{
    build_ranked_index, compute_active_minutes, day_offset, fallback_session_title, file_sig,
    find_first_day, list_files, resolve_project_root, round1, round2, round4, top_key_stable,
    valid_agg_duration_ms, valid_ttft_ms, FileSig,
};
use super::UnifiedEvent;
use crate::models::{DshDetail, DshSessionRow, DshUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{Local, NaiveDate, TimeZone, Timelike};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct RawDshUsage {
    pub ts_ms: i64,
    pub model: String,
    pub provider: String,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub e2e_ms: Option<u64>,
    pub decode_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct RawDshTool {
    pub ts_ms: i64,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct ParsedDshFile {
    pub sig: FileSig,
    pub sid: String,
    pub project: String,
    pub title: String,
    pub start_ts_ms: Option<i64>,
    pub usages: Vec<RawDshUsage>,
    pub prompt_ts: Vec<i64>,
    pub tools: Vec<RawDshTool>,
    pub retries: Vec<i64>,
    pub compactions: Vec<i64>,
    pub aborts: Vec<i64>,
    pub errors: Vec<i64>,
    pub activities: Vec<i64>,
}

pub struct DshAggregateResult {
    pub events: Vec<UnifiedEvent>,
    pub detail: DshDetail,
    pub unpriced: BTreeMap<String, u64>,
}

fn tool_category(name: &str) -> &'static str {
    if name.starts_with("mcp__") {
        return "MCP 工具";
    }
    match name {
        "bash" | "job_output" | "job_kill" => "命令行",
        "read" | "read_image" | "grep" | "glob" => "读文件与搜索",
        "edit" | "write" => "改文件",
        "web_fetch" | "web_search" => "联网",
        "ask_user_question" | "present" | "todo_write" | "skill" | "plugin_manager" => "交互与扩展",
        _ => "其他",
    }
}

fn provider_label(p: &str) -> String {
    match p {
        "deepseek-account" => "DeepSeek 官方".into(),
        "aliyun" => "阿里云百炼".into(),
        "" => "未知".into(),
        other => other.to_string(),
    }
}

fn read_dsh_text(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    let raw = fs::read(path).ok()?;
    if name.ends_with(".zstd") || name.ends_with(".zst") {
        let decoded = zstd::stream::decode_all(Cursor::new(raw)).ok()?;
        Some(String::from_utf8_lossy(&decoded).into_owned())
    } else {
        Some(String::from_utf8_lossy(&raw).into_owned())
    }
}

fn extract_user_text(data: &serde_json::Map<String, serde_json::Value>) -> String {
    if let Some(arr) = data.get("content").and_then(|v| v.as_array()) {
        for block in arr {
            if block.get("type").and_then(|v| v.as_str()) == Some("text") {
                if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                    let collapsed: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !collapsed.is_empty() {
                        return collapsed.chars().take(120).collect();
                    }
                }
            }
        }
    }
    String::new()
}

fn parse_single_file(path: &Path, sig: FileSig, home: &Path) -> Option<ParsedDshFile> {
    let text = read_dsh_text(path)?;
    let fallback_sid = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "session".into());

    let mut sid = fallback_sid;
    let mut project = "未记录项目".to_string();
    let mut proj_cache: HashMap<String, String> = HashMap::new();
    let mut title = String::new();
    let mut first_user_title = String::new();
    let mut start_ts_ms: Option<i64> = None;

    let mut usages = Vec::new();
    let mut prompt_ts = Vec::new();
    let mut tools = Vec::new();
    let mut retries = Vec::new();
    let mut compactions = Vec::new();
    let mut aborts = Vec::new();
    let mut errors = Vec::new();
    let mut activities = Vec::new();
    let mut step_starts: HashMap<(u64, u64), i64> = HashMap::new();

    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let Ok(d) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let typ = d.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let ts_ms = d.get("time").and_then(|v| v.as_i64());

        if let Some(ms) = ts_ms {
            if start_ts_ms.is_none_or(|cur| ms < cur) {
                start_ts_ms = Some(ms);
            }
        }

        if typ == "session" {
            if let Some(id) = d.get("id").and_then(|v| v.as_str()) {
                if !id.is_empty() {
                    sid = id.to_string();
                }
            }
            if let Some(cwd) = d.get("cwd").and_then(|v| v.as_str()) {
                if !cwd.is_empty() {
                    project = resolve_project_root(cwd, home, &mut proj_cache);
                }
            }
            if let Some(ca) = d.get("createdAt").and_then(|v| v.as_i64()) {
                if start_ts_ms.is_none_or(|cur| ca < cur) {
                    start_ts_ms = Some(ca);
                }
            }
            continue;
        }

        let Some(data) = d.get("data").and_then(|v| v.as_object()) else {
            continue;
        };

        match typ {
            "session/title" => {
                if let Some(t) = data.get("title").and_then(|v| v.as_str()) {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        title = trimmed.chars().take(120).collect();
                    }
                }
            }
            "user/message" => {
                let kind = data
                    .get("source")
                    .and_then(|s| s.get("kind"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if kind == "user" {
                    if let Some(ms) = ts_ms {
                        prompt_ts.push(ms);
                        activities.push(ms.div_euclid(1000));
                    }
                    if first_user_title.is_empty() {
                        first_user_title = extract_user_text(data);
                    }
                }
            }
            "step/start" | "llm/retry-started" => {
                // 发生重试时以最新重试发起时刻覆盖本步起点，避免把退避等待计入 TTFT
                if let (Some(ms), Some(turn), Some(step)) = (
                    ts_ms,
                    data.get("turn").and_then(|v| v.as_u64()),
                    data.get("step").and_then(|v| v.as_u64()),
                ) {
                    step_starts.insert((turn, step), ms);
                }
            }
            "assistant/message" => {
                let Some(ms) = ts_ms else { continue };
                activities.push(ms.div_euclid(1000));
                let Some(u) = data.get("usage").and_then(|v| v.as_object()) else {
                    continue;
                };
                let src = data
                    .get("message")
                    .and_then(|m| m.get("source"))
                    .and_then(|s| s.as_object());
                let model = src
                    .and_then(|s| s.get("model"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("deepseek-flash")
                    .to_string();
                let provider = src
                    .and_then(|s| s.get("provider"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("deepseek-account")
                    .to_string();
                let input = u.get("inputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let cache_read = u
                    .get("cacheReadTokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let cache_write = u
                    .get("cacheWriteTokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let output = u.get("outputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                if input == 0 && cache_read == 0 && cache_write == 0 && output == 0 {
                    continue;
                }

                let step_start = data
                    .get("turn")
                    .and_then(|v| v.as_u64())
                    .zip(data.get("step").and_then(|v| v.as_u64()))
                    .and_then(|key| step_starts.get(&key).copied());

                let mut first_tok_ts: Option<i64> = None;
                let mut last_tok_ts: Option<i64> = None;
                if let Some(stream) = data.get("stream").and_then(|v| v.as_array()) {
                    for item in stream {
                        if let Some(t0) = item
                            .get("time")
                            .or_else(|| item.get("time0"))
                            .and_then(|v| v.as_i64())
                        {
                            first_tok_ts = Some(first_tok_ts.map_or(t0, |cur| cur.min(t0)));
                        }
                        if let Some(t1) = item
                            .get("time")
                            .or_else(|| item.get("time1"))
                            .or_else(|| item.get("time0"))
                            .and_then(|v| v.as_i64())
                        {
                            last_tok_ts = Some(last_tok_ts.map_or(t1, |cur| cur.max(t1)));
                        }
                    }
                }
                let end_ts = last_tok_ts.unwrap_or(ms);
                let e2e_ms = step_start
                    .filter(|&st| end_ts > st)
                    .map(|st| (end_ts - st) as u64);
                let decode_ms = first_tok_ts
                    .filter(|&ft| end_ts > ft)
                    .map(|ft| (end_ts - ft) as u64);
                let ttft_ms = step_start
                    .zip(first_tok_ts)
                    .filter(|(st, ft)| ft >= st)
                    .map(|(st, ft)| (ft - st) as u64);

                usages.push(RawDshUsage {
                    ts_ms: ms,
                    model,
                    provider,
                    input,
                    cache_read,
                    cache_write,
                    output,
                    e2e_ms,
                    decode_ms,
                    ttft_ms,
                });
            }
            "compaction/summary" => {
                let Some(ms) = ts_ms else { continue };
                compactions.push(ms);
                if let Some(u) = data.get("usage").and_then(|v| v.as_object()) {
                    let model = data
                        .get("model")
                        .and_then(|v| v.as_str())
                        .unwrap_or("deepseek-flash")
                        .to_string();
                    let provider = data
                        .get("provider")
                        .and_then(|v| v.as_str())
                        .unwrap_or("deepseek-account")
                        .to_string();
                    let input = u.get("inputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    let cache_read = u
                        .get("cacheReadTokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let cache_write = u
                        .get("cacheWriteTokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let output = u.get("outputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    if input > 0 || cache_read > 0 || cache_write > 0 || output > 0 {
                        usages.push(RawDshUsage {
                            ts_ms: ms,
                            model,
                            provider,
                            input,
                            cache_read,
                            cache_write,
                            output,
                            e2e_ms: None,
                            decode_ms: None,
                            ttft_ms: None,
                        });
                    }
                }
            }
            "compaction/prune" => {
                if let Some(ms) = ts_ms {
                    compactions.push(ms);
                }
            }
            "tool/call" => {
                if let Some(ms) = ts_ms {
                    let name = data
                        .get("name")
                        .or_else(|| data.get("toolName"))
                        .or_else(|| data.get("tool"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_string();
                    tools.push(RawDshTool { ts_ms: ms, name });
                    activities.push(ms.div_euclid(1000));
                }
            }
            "llm/retry" => {
                if let Some(ms) = ts_ms {
                    retries.push(ms);
                }
            }
            "turn/end" => {
                if let Some(ms) = ts_ms {
                    let kind = data
                        .get("reason")
                        .and_then(|r| r.get("kind"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if kind == "aborted" || kind == "interrupted" {
                        aborts.push(ms);
                    } else if kind == "error" {
                        errors.push(ms);
                    }
                }
            }
            _ => {}
        }
    }

    if title.is_empty() {
        title = first_user_title;
    }

    Some(ParsedDshFile {
        sig,
        sid,
        project,
        title,
        start_ts_ms,
        usages,
        prompt_ts,
        tools,
        retries,
        compactions,
        aborts,
        errors,
        activities,
    })
}

pub fn sync_and_aggregate(
    cache: &mut HashMap<PathBuf, ParsedDshFile>,
    home: &Path,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<DshAggregateResult> {
    let base = home.join(".dsh/sessions");

    let mut files: Vec<PathBuf> = if home.as_os_str().is_empty() {
        Vec::new()
    } else {
        // 目录列举出错时沿用已缓存的文件，避免瞬态失败清空数据
        list_files(&base, usize::MAX, |p| {
            let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            n.ends_with(".jsonl.zstd") || n.ends_with(".jsonl.zst") || n.ends_with(".jsonl")
        })
        .unwrap_or_else(|| cache.keys().cloned().collect())
    };
    files.sort();

    let prev_len = cache.len();
    let live_set: HashSet<PathBuf> = files.iter().cloned().collect();
    cache.retain(|k, _| live_set.contains(k));
    let removed_any = cache.len() != prev_len;

    let mut to_parse: Vec<(PathBuf, FileSig)> = Vec::new();
    for p in &files {
        let Some(sig) = file_sig(p) else { continue };
        if cache.get(p).is_none_or(|e| e.sig != sig) {
            to_parse.push((p.clone(), sig));
        }
    }

    if !force_reaggregate && !removed_any && to_parse.is_empty() {
        return None;
    }

    if !to_parse.is_empty() {
        let parsed: Vec<(PathBuf, Option<ParsedDshFile>)> = to_parse
            .into_par_iter()
            .map(|(p, sig)| {
                let res = parse_single_file(&p, sig, home);
                (p, res)
            })
            .collect();
        for (p, item) in parsed {
            if let Some(f) = item {
                cache.insert(p, f);
            }
        }
    }

    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut unified_events: Vec<UnifiedEvent> = Vec::new();
    #[derive(Default)]
    struct DshUsageBucket {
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
    let mut usage_map: HashMap<(String, u32, String, String, String), DshUsageBucket> =
        HashMap::new();
    let mut prompts_map: HashMap<(String, u32, String), u64> = HashMap::new();
    let mut tools_map: HashMap<(String, String, String), u64> = HashMap::new();
    // events[day] = (retries, compactions, aborts, errors)
    let mut events_map: BTreeMap<String, (u64, u64, u64, u64)> = BTreeMap::new();
    let mut session_days: HashSet<(String, String)> = HashSet::new();
    let mut activity: Vec<(i64, String, String)> = Vec::new();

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
        providers: HashMap<String, u64>,
    }
    let mut sessions_map: HashMap<String, SessAcc> = HashMap::new();

    for p in &files {
        let Some(f) = cache.get(p) else { continue };
        let Some(start_ms) = f.start_ts_ms else {
            continue;
        };

        let sess = sessions_map
            .entry(f.sid.clone())
            .or_insert_with(|| SessAcc {
                id: f.sid.clone(),
                project: f.project.clone(),
                title: f.title.clone(),
                start_ts: start_ms.div_euclid(1000),
                prompts: 0,
                reqs: 0,
                tools: 0,
                inp: 0,
                cr: 0,
                cw: 0,
                out: 0,
                cost: 0.0,
                models: HashMap::new(),
                providers: HashMap::new(),
            });
        if start_ms.div_euclid(1000) < sess.start_ts {
            sess.start_ts = start_ms.div_euclid(1000);
        }
        if sess.title.is_empty() && !f.title.is_empty() {
            sess.title = f.title.clone();
        }

        for &s in &f.activities {
            activity.push((s, f.project.clone(), f.sid.clone()));
        }
        for &ms in &f.retries {
            if let Some(dt) = Local.timestamp_millis_opt(ms).single() {
                events_map
                    .entry(dt.format("%Y-%m-%d").to_string())
                    .or_insert((0, 0, 0, 0))
                    .0 += 1;
            }
        }
        for &ms in &f.compactions {
            if let Some(dt) = Local.timestamp_millis_opt(ms).single() {
                events_map
                    .entry(dt.format("%Y-%m-%d").to_string())
                    .or_insert((0, 0, 0, 0))
                    .1 += 1;
            }
        }
        for &ms in &f.aborts {
            if let Some(dt) = Local.timestamp_millis_opt(ms).single() {
                events_map
                    .entry(dt.format("%Y-%m-%d").to_string())
                    .or_insert((0, 0, 0, 0))
                    .2 += 1;
            }
        }
        for &ms in &f.errors {
            if let Some(dt) = Local.timestamp_millis_opt(ms).single() {
                events_map
                    .entry(dt.format("%Y-%m-%d").to_string())
                    .or_insert((0, 0, 0, 0))
                    .3 += 1;
            }
        }
        for &ms in &f.prompt_ts {
            if let Some(dt) = Local.timestamp_millis_opt(ms).single() {
                let day_str = dt.format("%Y-%m-%d").to_string();
                *prompts_map
                    .entry((day_str.clone(), dt.hour(), f.project.clone()))
                    .or_insert(0) += 1;
                session_days.insert((day_str, f.sid.clone()));
                sess.prompts += 1;
            }
        }
        for t in &f.tools {
            if let Some(dt) = Local.timestamp_millis_opt(t.ts_ms).single() {
                let day_str = dt.format("%Y-%m-%d").to_string();
                *tools_map
                    .entry((day_str, f.project.clone(), t.name.clone()))
                    .or_insert(0) += 1;
                sess.tools += 1;
            }
        }

        for u in &f.usages {
            let Some(dt) = Local.timestamp_millis_opt(u.ts_ms).single() else {
                continue;
            };
            let day_str = dt.format("%Y-%m-%d").to_string();
            session_days.insert((day_str.clone(), f.sid.clone()));

            let cb = match pricing.deepseek_cost(
                &u.model,
                u.ts_ms,
                u.input,
                u.cache_read,
                u.cache_write,
                u.output,
            ) {
                Some(b) => b,
                None => {
                    *unpriced.entry(u.model.clone()).or_insert(0) += 1;
                    CostBreakdown::default()
                }
            };
            let cost = cb.total();
            let prov_lbl = provider_label(&u.provider);

            let b = usage_map
                .entry((
                    day_str.clone(),
                    dt.hour(),
                    f.project.clone(),
                    u.model.clone(),
                    prov_lbl.clone(),
                ))
                .or_default();
            b.n += 1;
            b.inp += u.input;
            b.cr += u.cache_read;
            b.cw += u.cache_write;
            b.out += u.output;
            b.cost += cost;
            b.ci += cb.c_in;
            b.ccr += cb.c_cr;
            b.ccw += cb.c_cw;
            b.co += cb.c_out;
            b.cache_saved += cb.cache_saved;
            if let Some(ms) = valid_agg_duration_ms(u.output, u.e2e_ms) {
                b.tps_out += u.output;
                b.tps_ms += ms;
            }
            if let Some(ms) = valid_agg_duration_ms(u.output, u.decode_ms) {
                b.dec_out += u.output;
                b.dec_ms += ms;
            }
            if let Some(ms) = valid_ttft_ms(u.ttft_ms) {
                b.ttft_ms += ms;
                b.ttft_n += 1;
            }

            sess.reqs += 1;
            sess.inp += u.input;
            sess.cr += u.cache_read;
            sess.cw += u.cache_write;
            sess.out += u.output;
            sess.cost += cost;
            *sess.models.entry(u.model.clone()).or_insert(0) += 1;
            *sess.providers.entry(prov_lbl.clone()).or_insert(0) += 1;

            unified_events.push(UnifiedEvent {
                platform: "dsh",
                requests: 1,
                session: f.sid.clone(),
                project: f.project.clone(),
                session_title: fallback_session_title(&sess.title, &f.sid),
                ts_ms: u.ts_ms,
                date: day_str,
                model: u.model.clone(),
                effort: prov_lbl,
                input: u.input,
                cache_read: u.cache_read,
                cache_write: u.cache_write,
                output: u.output,
                cost,
                ci: cb.c_in,
                ccr: cb.c_cr,
                ccw: cb.c_cw,
                co: cb.c_out,
                e2e_ms: u.e2e_ms,
                decode_ms: u.decode_ms,
                ttft_ms: u.ttft_ms,
            });
        }
    }

    let active_stats = compute_active_minutes(&mut activity);
    let mut sessions: Vec<SessAcc> = sessions_map
        .into_values()
        .filter(|s| s.reqs > 0 || s.prompts > 0)
        .collect();
    sessions.sort_by_key(|s| s.start_ts);

    let first_day = find_first_day(
        today,
        usage_map
            .keys()
            .map(|k| k.0.as_str())
            .chain(prompts_map.keys().map(|k| k.0.as_str()))
            .chain(tools_map.keys().map(|k| k.0.as_str())),
    );

    let mut proj_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, proj, _, _), b) in &usage_map {
        *proj_score.entry(proj.clone()).or_insert(0) += b.inp + b.cr + b.cw + b.out;
    }
    for s in &sessions {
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

    let mut prov_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, _, _, pv), b) in &usage_map {
        *prov_score.entry(pv.clone()).or_insert(0) += b.n;
    }
    let (providers, prov_i) = build_ranked_index(prov_score);

    let mut tool_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, t), cnt) in &tools_map {
        *tool_score.entry(t.clone()).or_insert(0) += *cnt;
    }
    let (tools, tool_i) = build_ranked_index(tool_score);

    let sess_i: HashMap<String, usize> = sessions
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();

    let usage_rows = usage_map
        .into_iter()
        .map(|((d, hr, proj, m, pv), b)| {
            DshUsageRow(
                day_offset(first_day, &d),
                hr,
                proj_i[&proj],
                model_i[&m],
                prov_i[&pv],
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
        .map(|(d, (r, c, a, e))| (day_offset(first_day, &d), r, c, a, e))
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, sid)| Some((day_offset(first_day, &d), *sess_i.get(&sid)?)))
        .collect();

    let session_rows = sessions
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
            let top_prov = top_key_stable(&s.providers)
                .and_then(|pv| prov_i.get(pv).copied())
                .map(|i| i as i64)
                .unwrap_or(-1);
            let title = fallback_session_title(&s.title, &s.id);
            DshSessionRow {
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
                top_prov_idx: top_prov,
                id: s.id,
                title,
            }
        })
        .collect();

    Some(DshAggregateResult {
        events: unified_events,
        detail: DshDetail {
            first_day: first_day.format("%Y-%m-%d").to_string(),
            today: today.format("%Y-%m-%d").to_string(),
            day_count: (today - first_day).num_days() + 1,
            projects,
            models,
            providers,
            tools: tools
                .into_iter()
                .map(|t| {
                    let cat = tool_category(&t).to_string();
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_dsh_parse_zstd_retry_timing_and_compaction() {
        let dir = std::env::temp_dir().join(format!("tokenbar_dsh_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sess_dir = dir.join("ds1");
        fs::create_dir_all(&sess_dir).unwrap();
        let lines = [
            r#"{"type":"session","id":"ds1","cwd":"/Users/alice/work/api","createdAt":1000}"#,
            r#"{"type":"user/message","time":1100,"data":{"source":{"kind":"user"},"content":[{"type":"text","text":"  查询\n接口  "}]}}"#,
            r#"{"type":"user/message","time":1150,"data":{"source":{"kind":"system"},"content":[{"type":"text","text":"提醒"}]}}"#,
            r#"{"type":"step/start","time":1200,"data":{"turn":1,"step":1}}"#,
            r#"{"type":"llm/retry","time":1900,"data":{}}"#,
            r#"{"type":"llm/retry-started","time":2000,"data":{"turn":1,"step":1}}"#,
            r#"{"type":"assistant/message","time":5100,"data":{"turn":1,"step":1,"usage":{"inputTokens":800,"cacheReadTokens":3200,"outputTokens":200},"message":{"source":{"model":"deepseek-pro","provider":"deepseek-api"}},"stream":[{"time0":2500,"time1":3000},{"time0":3000,"time1":5000}]}}"#,
            r#"{"type":"assistant/message","time":5200,"data":{"usage":{"inputTokens":0,"outputTokens":0}}}"#,
            r#"{"type":"tool/call","time":5300,"data":{"toolName":"read_file"}}"#,
            r#"{"type":"compaction/summary","time":6000,"data":{"usage":{"inputTokens":300,"outputTokens":50}}}"#,
            r#"{"type":"turn/end","time":7000,"data":{"reason":{"kind":"aborted"}}}"#,
        ];
        let path = sess_dir.join("events.jsonl.zst");
        let compressed = zstd::stream::encode_all(Cursor::new(lines.join("\n")), 3).unwrap();
        fs::write(&path, compressed).unwrap();

        let sig = FileSig {
            mtime_ms: 1,
            size: 1,
        };
        let parsed = parse_single_file(&path, sig, Path::new("/Users/alice")).unwrap();
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(parsed.sid, "ds1");
        assert_eq!(parsed.project, "~/work/api");
        // 无 session/title 时用第一条用户提问作标题，空白折叠
        assert_eq!(parsed.title, "查询 接口");
        assert_eq!(parsed.start_ts_ms, Some(1000));
        assert_eq!(parsed.prompt_ts, vec![1100]);
        assert_eq!(parsed.tools.len(), 1);
        assert_eq!(parsed.tools[0].name, "read_file");
        assert_eq!(parsed.retries, vec![1900]);
        assert_eq!(parsed.compactions, vec![6000]);
        assert_eq!(parsed.aborts, vec![7000]);
        assert!(parsed.errors.is_empty());

        // 全 0 用量的回复跳过；压缩摘要的用量按默认模型入账
        assert_eq!(parsed.usages.len(), 2);
        let u = &parsed.usages[0];
        assert_eq!(
            (u.model.as_str(), u.provider.as_str()),
            ("deepseek-pro", "deepseek-api")
        );
        assert_eq!((u.input, u.cache_read, u.output), (800, 3200, 200));
        // 重试发起时刻覆盖步骤起点，退避等待不计入首字延迟
        assert_eq!(u.ttft_ms, Some(500));
        assert_eq!(u.e2e_ms, Some(3000));
        assert_eq!(u.decode_ms, Some(2500));
        let c = &parsed.usages[1];
        assert_eq!(c.model, "deepseek-flash");
        assert_eq!((c.input, c.output, c.e2e_ms), (300, 50, None));
    }
}
