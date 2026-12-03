use crate::models::{DshDetail, DshSessionRow, DshUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{Local, NaiveDate, TimeZone, Timelike};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSig {
    pub mtime_ms: u128,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct RawDshUsage {
    pub ts_ms: i64,
    pub model: String,
    pub provider: String,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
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

#[derive(Debug, Clone)]
pub struct UnifiedDshEvent {
    pub session: String,
    pub project: String,
    pub session_title: String,
    pub ts_ms: i64,
    pub date: String,
    pub model: String,
    pub provider: String,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub cost: f64,
    pub ci: f64,
    pub ccr: f64,
    pub ccw: f64,
    pub co: f64,
}

pub struct DshAggregateResult {
    pub events: Vec<UnifiedDshEvent>,
    pub detail: DshDetail,
    pub zst_files: u64,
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

fn project_of(cwd: &str, home: &Path, home_str: &str) -> String {
    if cwd.is_empty() {
        return "未记录项目".into();
    }
    let path = Path::new(cwd);
    let mut resolved = cwd.to_string();
    for candidate in path.ancestors() {
        if candidate == home || !candidate.starts_with(home) {
            break;
        }
        if candidate.join(".git").exists() {
            resolved = candidate.to_string_lossy().into_owned();
            break;
        }
    }
    if !home_str.is_empty() && resolved.starts_with(home_str) {
        format!("~{}", &resolved[home_str.len()..])
    } else {
        resolved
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

fn parse_single_file(
    path: &Path,
    sig: FileSig,
    home: &Path,
    home_str: &str,
) -> Option<ParsedDshFile> {
    let text = read_dsh_text(path)?;
    let fallback_sid = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "session".into());

    let mut sid = fallback_sid;
    let mut project = "未记录项目".to_string();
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
                    project = project_of(cwd, home, home_str);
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
                usages.push(RawDshUsage {
                    ts_ms: ms,
                    model,
                    provider,
                    input,
                    cache_read,
                    cache_write,
                    output,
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
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<DshAggregateResult> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let home_str = home.to_string_lossy().to_string();
    let base = home.join(".dsh/sessions");

    let mut files: Vec<PathBuf> = if base.exists() {
        WalkDir::new(&base)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .filter(|p| {
                let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                n.ends_with(".jsonl.zstd") || n.ends_with(".jsonl.zst") || n.ends_with(".jsonl")
            })
            .collect()
    } else {
        Vec::new()
    };
    files.sort();

    let prev_len = cache.len();
    let live_set: HashSet<PathBuf> = files.iter().cloned().collect();
    cache.retain(|k, _| live_set.contains(k));
    let removed_any = cache.len() != prev_len;

    let mut to_parse: Vec<(PathBuf, FileSig)> = Vec::new();
    for p in &files {
        let Ok(meta) = fs::metadata(p) else { continue };
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let sig = FileSig {
            mtime_ms,
            size: meta.len(),
        };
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
                let res = parse_single_file(&p, sig, &home, &home_str);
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
    let mut unified_events: Vec<UnifiedDshEvent> = Vec::new();
    // usage[(day, hr, proj, model, prov)] = (n, in, cr, cw, out, cost, ci, ccr, ccw, co, cache_saved)
    #[allow(clippy::type_complexity)]
    let mut usage_map: HashMap<
        (String, u32, String, String, String),
        (u64, u64, u64, u64, u64, f64, f64, f64, f64, f64, f64),
    > = HashMap::new();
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
                .or_insert((0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0));
            b.0 += 1;
            b.1 += u.input;
            b.2 += u.cache_read;
            b.3 += u.cache_write;
            b.4 += u.output;
            b.5 += cost;
            b.6 += cb.c_in;
            b.7 += cb.c_cr;
            b.8 += cb.c_cw;
            b.9 += cb.c_out;
            b.10 += cb.cache_saved;

            sess.reqs += 1;
            sess.inp += u.input;
            sess.cr += u.cache_read;
            sess.cw += u.cache_write;
            sess.out += u.output;
            sess.cost += cost;
            *sess.models.entry(u.model.clone()).or_insert(0) += 1;
            *sess.providers.entry(prov_lbl.clone()).or_insert(0) += 1;

            unified_events.push(UnifiedDshEvent {
                session: f.sid.clone(),
                project: f.project.clone(),
                session_title: if sess.title.is_empty() {
                    f.sid.chars().take(16).collect()
                } else {
                    sess.title.clone()
                },
                ts_ms: u.ts_ms,
                date: day_str,
                model: u.model.clone(),
                provider: prov_lbl,
                input: u.input,
                cache_read: u.cache_read,
                cache_write: u.cache_write,
                output: u.output,
                cost,
                ci: cb.c_in,
                ccr: cb.c_cr,
                ccw: cb.c_cw,
                co: cb.c_out,
            });
        }
    }

    activity.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut active_slot: HashMap<(String, u32, String), f64> = HashMap::new();
    let mut active_sess: HashMap<String, f64> = HashMap::new();
    let mut last_in_sess: HashMap<String, i64> = HashMap::new();

    for w in activity.windows(2) {
        let gap = w[1].0 - w[0].0;
        if (0..=600).contains(&gap) {
            if let Some(dt0) = Local.timestamp_opt(w[0].0, 0).single() {
                let key = (
                    dt0.format("%Y-%m-%d").to_string(),
                    dt0.hour(),
                    w[1].1.clone(),
                );
                *active_slot.entry(key).or_insert(0.0) += gap as f64 / 60.0;
            }
        }
    }
    for (ts, _, sid) in &activity {
        if let Some(prev) = last_in_sess.get(sid) {
            let gap = ts - prev;
            if (0..=600).contains(&gap) {
                *active_sess.entry(sid.clone()).or_insert(0.0) += gap as f64 / 60.0;
            }
        }
        last_in_sess.insert(sid.clone(), *ts);
    }

    let mut sessions: Vec<SessAcc> = sessions_map
        .into_values()
        .filter(|s| s.reqs > 0 || s.prompts > 0)
        .collect();
    sessions.sort_by_key(|s| s.start_ts);

    let mut first_day = today;
    for d in usage_map
        .keys()
        .map(|k| &k.0)
        .chain(prompts_map.keys().map(|k| &k.0))
    {
        if let Ok(nd) = NaiveDate::parse_from_str(d, "%Y-%m-%d") {
            if nd < first_day {
                first_day = nd;
            }
        }
    }
    let day_idx = |d: &str| -> i64 {
        NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .map(|nd| (nd - first_day).num_days())
            .unwrap_or(0)
    };

    let mut proj_score: HashMap<String, f64> = HashMap::new();
    for ((_, _, proj, _, _), b) in &usage_map {
        *proj_score.entry(proj.clone()).or_insert(0.0) += (b.1 + b.2 + b.3 + b.4) as f64;
    }
    for s in &sessions {
        *proj_score.entry(s.project.clone()).or_insert(0.0) += 0.0001;
    }
    let mut projects: Vec<String> = proj_score.keys().cloned().collect();
    projects.sort_by(|a, b| {
        proj_score[b]
            .partial_cmp(&proj_score[a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cmp(b))
    });
    let proj_i: HashMap<String, usize> = projects
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), i))
        .collect();

    let mut model_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, _, m, _), b) in &usage_map {
        *model_score.entry(m.clone()).or_insert(0) += b.1 + b.2 + b.3 + b.4;
    }
    let mut models: Vec<String> = model_score.keys().cloned().collect();
    models.sort_by(|a, b| model_score[b].cmp(&model_score[a]).then_with(|| a.cmp(b)));
    let model_i: HashMap<String, usize> = models
        .iter()
        .enumerate()
        .map(|(i, m)| (m.clone(), i))
        .collect();

    let mut prov_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, _, _, pv), b) in &usage_map {
        *prov_score.entry(pv.clone()).or_insert(0) += b.0;
    }
    let mut providers: Vec<String> = prov_score.keys().cloned().collect();
    providers.sort_by(|a, b| prov_score[b].cmp(&prov_score[a]).then_with(|| a.cmp(b)));
    let prov_i: HashMap<String, usize> = providers
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), i))
        .collect();

    let mut tool_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, t), cnt) in &tools_map {
        *tool_score.entry(t.clone()).or_insert(0) += *cnt;
    }
    let mut tools: Vec<String> = tool_score.keys().cloned().collect();
    tools.sort_by(|a, b| tool_score[b].cmp(&tool_score[a]).then_with(|| a.cmp(b)));
    let tool_i: HashMap<String, usize> = tools
        .iter()
        .enumerate()
        .map(|(i, t)| (t.clone(), i))
        .collect();

    let sess_i: HashMap<String, usize> = sessions
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();

    let usage_rows = usage_map
        .into_iter()
        .map(|((d, hr, proj, m, pv), b)| {
            DshUsageRow(
                day_idx(&d),
                hr,
                proj_i[&proj],
                model_i[&m],
                prov_i[&pv],
                b.0,
                b.1,
                b.2,
                b.3,
                b.4,
                round4(b.5),
                round4(b.6),
                round4(b.7),
                round4(b.8),
                round4(b.9),
                round4(b.10),
            )
        })
        .collect();

    let prompt_rows = prompts_map
        .into_iter()
        .filter_map(|((d, hr, proj), cnt)| Some((day_idx(&d), hr, *proj_i.get(&proj)?, cnt)))
        .collect();

    let active_rows = active_slot
        .into_iter()
        .filter_map(|((d, hr, proj), mins)| {
            Some((day_idx(&d), hr, *proj_i.get(&proj)?, round2(mins)))
        })
        .collect();

    let tool_rows = tools_map
        .into_iter()
        .filter_map(|((d, proj, t), cnt)| {
            Some((day_idx(&d), *proj_i.get(&proj)?, *tool_i.get(&t)?, cnt))
        })
        .collect();

    let event_rows = events_map
        .into_iter()
        .map(|(d, (r, c, a, e))| (day_idx(&d), r, c, a, e))
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, sid)| Some((day_idx(&d), *sess_i.get(&sid)?)))
        .collect();

    let session_rows = sessions
        .into_iter()
        .map(|s| {
            let dt = Local
                .timestamp_opt(s.start_ts, 0)
                .single()
                .unwrap_or_else(Local::now);
            let top_model = s
                .models
                .iter()
                .max_by_key(|(_, c)| *c)
                .and_then(|(m, _)| model_i.get(m).copied())
                .map(|i| i as i64)
                .unwrap_or(-1);
            let top_prov = s
                .providers
                .iter()
                .max_by_key(|(_, c)| *c)
                .and_then(|(pv, _)| prov_i.get(pv).copied())
                .map(|i| i as i64)
                .unwrap_or(-1);
            DshSessionRow {
                proj_idx: *proj_i.get(&s.project).unwrap_or(&0),
                day_idx: day_idx(&dt.format("%Y-%m-%d").to_string()),
                hour: dt.hour(),
                prompts: s.prompts,
                active_min: round1(*active_sess.get(&s.id).unwrap_or(&0.0)),
                reqs: s.reqs,
                tools: s.tools,
                r#in: s.inp,
                cr: s.cr,
                cw: s.cw,
                out: s.out,
                cost: round4(s.cost),
                top_model_idx: top_model,
                top_prov_idx: top_prov,
                title: if s.title.is_empty() {
                    s.id.chars().take(16).collect()
                } else {
                    s.title
                },
            }
        })
        .collect();

    let zst_files = files
        .iter()
        .filter(|p| {
            let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            n.ends_with(".zstd") || n.ends_with(".zst")
        })
        .count() as u64;

    Some(DshAggregateResult {
        events: unified_events,
        detail: DshDetail {
            first_day: first_day.format("%Y-%m-%d").to_string(),
            today: today.format("%Y-%m-%d").to_string(),
            day_count: (today - first_day).num_days() + 1,
            idle_gap_minutes: 10,
            files_scanned: files.len(),
            unpriced: unpriced.clone(),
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
        zst_files,
        unpriced,
    })
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}
