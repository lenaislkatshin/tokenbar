use super::common::{
    build_ranked_index, compute_active_minutes, day_offset, fallback_session_title, file_meta_sig,
    find_first_day, home_dir, read_dir_entries, resolve_project_root, round1, round2, round4,
    top_key_stable, valid_agg_duration_ms, valid_ttft_ms,
};
use super::UnifiedEvent;
use crate::models::{KimiDetail, KimiSessionRow, KimiUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KimiSessionSig {
    pub state: (u128, u64),
    pub log: (u128, u64),
    pub wires: Vec<(String, u128, u64)>,
}

#[derive(Debug, Clone)]
pub struct RawKimiAsst {
    pub session_id: String,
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
pub struct RawKimiPrompt {
    pub session_id: String,
    pub ts_ms: i64,
    pub project: String,
}

#[derive(Debug, Clone)]
pub struct RawKimiTool {
    pub session_id: String,
    pub ts_ms: i64,
    pub name: String,
}

#[derive(Debug, Clone, Copy)]
pub enum KimiEventKind {
    Compaction,
    Abort,
    Error,
}

#[derive(Debug, Clone)]
pub struct RawKimiEvent {
    pub ts_ms: i64,
    pub kind: KimiEventKind,
}

#[derive(Debug, Clone)]
pub struct ParsedKimiSession {
    pub sig: KimiSessionSig,
    pub id: String,
    pub project: String,
    pub title: String,
    pub start_ts_ms: i64,
    pub assistants: Vec<RawKimiAsst>,
    pub prompts: Vec<RawKimiPrompt>,
    pub tools: Vec<RawKimiTool>,
    pub events: Vec<RawKimiEvent>,
    pub activities: Vec<(i64, String, String)>,
}

pub struct KimiAggregateResult {
    pub events: Vec<UnifiedEvent>,
    pub detail: KimiDetail,
    pub unpriced: BTreeMap<String, u64>,
}

struct LogLatencySample {
    ts_ms: i64,
    output_tokens: u64,
    ttft_ms: u64,
    decode_ms: u64,
    used: bool,
}

fn normalize_kimi_model(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed.rsplit('/').next().unwrap_or(trimmed).trim();
    match stripped.to_lowercase().as_str() {
        "k3.1-pro" | "kimi-k3.1-pro" => "kimi-k3.1-pro".into(),
        "k3.1-pro-highspeed" | "kimi-k3.1-pro-highspeed" => "kimi-k3.1-pro-highspeed".into(),
        "k3" | "k3-256k" | "kimi-k3" => "kimi-k3".into(),
        "kimi-for-coding" | "kimi-k2.7-code" => "kimi-k2.7-code".into(),
        "kimi-for-coding-highspeed" | "kimi-k2.7-code-highspeed" => {
            "kimi-k2.7-code-highspeed".into()
        }
        "kimi-k2.6" | "k2.6" => "kimi-k2.6".into(),
        "" => "未知模型".into(),
        _ => stripped.to_string(),
    }
}

fn normalize_thinking(effort: Option<&str>) -> String {
    let Some(raw) = effort.map(str::trim).filter(|s| !s.is_empty()) else {
        return "未记录".into();
    };
    let lower = raw.to_lowercase();
    match lower.as_str() {
        "none" | "off" | "disabled" => "关闭".into(),
        _ => lower,
    }
}

fn tool_category(name: &str) -> &'static str {
    if name.starts_with("mcp_") || name.starts_with("mcp__") {
        return "MCP 工具";
    }
    match name.to_lowercase().as_str() {
        "bash" | "shell" | "taskoutput" | "taskstop" | "task_output" | "task_stop" => "命令行",
        "read" | "readmediafile" | "grep" | "glob" | "ls" | "find" => "读文件与搜索",
        "edit" | "write" | "multiedit" | "patch" => "改文件",
        "webfetch" | "websearch" | "web_fetch" | "web_search" | "fetchurl" => "联网",
        "todolist" | "todowrite" | "skill" | "agent" | "task" => "代理与任务",
        _ => "其他",
    }
}

fn parse_kimi_log_latencies(log_path: &Path) -> Vec<LogLatencySample> {
    let Ok(text) = fs::read_to_string(log_path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        if !line.contains("llm response") {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(ts_str) = parts.next() else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(ts_str) else {
            continue;
        };
        let mut output_tokens = 0u64;
        let mut ttft_ms = 0u64;
        let mut server_decode_ms = None;
        let mut stream_dur_ms = None;
        for token in parts {
            if let Some((k, v)) = token.split_once('=') {
                match k {
                    "outputTokens" => output_tokens = v.parse().unwrap_or(0),
                    "ttftMs" => ttft_ms = v.parse().unwrap_or(0),
                    "serverDecodeMs" => server_decode_ms = v.parse::<u64>().ok(),
                    "streamDurationMs" => stream_dur_ms = v.parse::<u64>().ok(),
                    _ => {}
                }
            }
        }
        let decode_ms = server_decode_ms.or(stream_dur_ms).unwrap_or(0);
        out.push(LogLatencySample {
            ts_ms: dt.timestamp_millis(),
            output_tokens,
            ttft_ms,
            decode_ms,
            used: false,
        });
    }
    out
}

/// 会话目录下各 agent 的 `(agent 名, wire.jsonl 路径)`，main 排在最前
type WireFiles = Vec<(String, PathBuf)>;

/// 列出 `工作区/会话` 两级目录下带 wire 文件的会话目录；任一层列举出错时返回 `None`
fn list_session_dirs(sessions_root: &Path) -> Option<Vec<(PathBuf, WireFiles)>> {
    let mut dirs = Vec::new();
    for ws_entry in read_dir_entries(sessions_root)? {
        let ws_path = ws_entry.path();
        if !ws_path.is_dir() || ws_entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        for sess_entry in read_dir_entries(&ws_path)? {
            let sp = sess_entry.path();
            if !sp.is_dir() {
                continue;
            }
            let wires = collect_wire_files(&sp)?;
            if !wires.is_empty() {
                dirs.push((sp, wires));
            }
        }
    }
    Some(dirs)
}

fn collect_wire_files(session_dir: &Path) -> Option<WireFiles> {
    let mut wires = Vec::new();
    for entry in read_dir_entries(&session_dir.join("agents"))? {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let wire = p.join("wire.jsonl");
        if wire.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            wires.push((name, wire));
        }
    }
    // main 优先，其余按字典序稳定遍历
    wires.sort_by(|a, b| {
        (a.0 != "main")
            .cmp(&(b.0 != "main"))
            .then_with(|| a.0.cmp(&b.0))
    });
    Some(wires)
}

fn session_sig(session_dir: &Path, wires: &[(String, PathBuf)]) -> KimiSessionSig {
    let state = file_meta_sig(&session_dir.join("state.json"));
    let log = file_meta_sig(&session_dir.join("logs/kimi-code.log"));
    let wire_sigs = wires
        .iter()
        .map(|(name, path)| {
            let (m, s) = file_meta_sig(path);
            (name.clone(), m, s)
        })
        .collect();
    KimiSessionSig {
        state,
        log,
        wires: wire_sigs,
    }
}

fn extract_prompt_text(val: &serde_json::Value) -> Option<String> {
    let arr = val.get("input").and_then(|v| v.as_array())?;
    for item in arr {
        if let Some(txt) = item.get("text").and_then(|v| v.as_str()) {
            let clean: String = txt.split_whitespace().collect::<Vec<_>>().join(" ");
            if !clean.is_empty() {
                return Some(clean.chars().take(60).collect());
            }
        }
    }
    None
}

pub fn parse_session_dir(
    session_dir: &Path,
    wires: &[(String, PathBuf)],
    sig: KimiSessionSig,
    home: &Path,
    proj_cache: &mut HashMap<String, String>,
) -> Option<ParsedKimiSession> {
    let fallback_id = session_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let state_val = fs::read_to_string(session_dir.join("state.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());

    let id = state_val
        .as_ref()
        .and_then(|v| v.get("id").and_then(|x| x.as_str()))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(fallback_id);

    let cwd = state_val
        .as_ref()
        .and_then(|v| v.get("cwd").and_then(|x| x.as_str()))
        .unwrap_or("");
    let project = resolve_project_root(cwd, home, proj_cache);

    let mut title = state_val
        .as_ref()
        .and_then(|v| v.get("title").and_then(|x| x.as_str()))
        .map(str::trim)
        .unwrap_or("")
        .to_string();

    let mut start_ts_ms = state_val
        .as_ref()
        .and_then(|v| {
            v.get("createdAt")
                .or_else(|| v.get("updatedAt"))
                .and_then(|x| x.as_i64())
        })
        .unwrap_or(0);

    let mut log_samples = parse_kimi_log_latencies(&session_dir.join("logs/kimi-code.log"));

    let mut assistants = Vec::new();
    let mut prompts = Vec::new();
    let mut tools = Vec::new();
    let mut events = Vec::new();
    let mut activities = Vec::new();
    let mut read_any = false;

    for (_, wire_path) in wires {
        let Ok(content) = fs::read_to_string(wire_path) else {
            continue;
        };
        read_any = true;
        let mut last_req_ts: Option<i64> = None;
        let mut last_req_model = String::new();
        let mut last_req_effort: Option<String> = None;

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) else {
                continue;
            };
            let ev_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
            let ts_ms = v
                .get("time")
                .or_else(|| v.get("created_at"))
                .and_then(|x| x.as_i64())
                .unwrap_or(0);
            if ts_ms > 0 && (start_ts_ms == 0 || ts_ms < start_ts_ms) {
                start_ts_ms = ts_ms;
            }

            match ev_type {
                "profile.bind" => {
                    if last_req_effort.is_none() {
                        last_req_effort = v
                            .get("thinkingEffort")
                            .and_then(|x| x.as_str())
                            .map(str::to_string);
                    }
                    if last_req_model.is_empty() {
                        if let Some(m) = v.get("modelAlias").and_then(|x| x.as_str()) {
                            last_req_model = m.to_string();
                        }
                    }
                }
                "llm.request" => {
                    if ts_ms > 0 {
                        last_req_ts = Some(ts_ms);
                    }
                    if let Some(m) = v
                        .get("model")
                        .or_else(|| v.get("modelAlias"))
                        .and_then(|x| x.as_str())
                    {
                        last_req_model = m.to_string();
                    }
                    if let Some(eff) = v.get("thinkingEffort").and_then(|x| x.as_str()) {
                        last_req_effort = Some(eff.to_string());
                    }
                }
                "usage.record" => {
                    let Some(u) = v.get("usage").and_then(|x| x.as_object()) else {
                        continue;
                    };
                    let inp = u.get("inputOther").and_then(|x| x.as_u64()).unwrap_or(0);
                    let cr = u
                        .get("inputCacheRead")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0);
                    let cw = u
                        .get("inputCacheCreation")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0);
                    let out = u.get("output").and_then(|x| x.as_u64()).unwrap_or(0);
                    if inp == 0 && cr == 0 && cw == 0 && out == 0 {
                        continue;
                    }
                    if ts_ms <= 0 {
                        continue;
                    }

                    let raw_model = v
                        .get("model")
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&last_req_model);
                    let model = normalize_kimi_model(raw_model);
                    let thinking = normalize_thinking(last_req_effort.as_deref());

                    let wire_e2e_ms = last_req_ts
                        .take()
                        .filter(|&req_ts| ts_ms > req_ts)
                        .map(|req_ts| (ts_ms - req_ts) as u64);

                    // 与同会话 kimi-code.log 的 llm response 精确配对获取 TTFT 与纯解码耗时
                    let mut ttft_ms = None;
                    let mut decode_ms = None;
                    if let Some(sample) = log_samples.iter_mut().find(|s| {
                        !s.used && s.output_tokens == out && (s.ts_ms - ts_ms).abs() <= 5_000
                    }) {
                        sample.used = true;
                        if sample.ttft_ms > 0 {
                            ttft_ms = Some(sample.ttft_ms);
                        }
                        if sample.decode_ms > 0 {
                            decode_ms = Some(sample.decode_ms);
                        }
                    }

                    let e2e_ms = wire_e2e_ms.or_else(|| match (ttft_ms, decode_ms) {
                        (Some(t), Some(d)) => Some(t.saturating_add(d)),
                        _ => None,
                    });

                    activities.push((ts_ms.div_euclid(1000), project.clone(), id.clone()));
                    assistants.push(RawKimiAsst {
                        session_id: id.clone(),
                        ts_ms,
                        project: project.clone(),
                        model,
                        thinking,
                        inp,
                        cache_read: cr,
                        cache_write: cw,
                        output: out,
                        e2e_ms,
                        decode_ms,
                        ttft_ms,
                    });
                }
                "turn.prompt" => {
                    let origin = v
                        .get("origin")
                        .and_then(|o| o.get("kind"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("user");
                    if origin == "user" && ts_ms > 0 {
                        if title.is_empty() {
                            if let Some(t) = extract_prompt_text(&v) {
                                title = t;
                            }
                        }
                        prompts.push(RawKimiPrompt {
                            session_id: id.clone(),
                            ts_ms,
                            project: project.clone(),
                        });
                        activities.push((ts_ms.div_euclid(1000), project.clone(), id.clone()));
                    }
                }
                "context.append_loop_event" => {
                    let Some(ev) = v.get("event") else {
                        continue;
                    };
                    let inner_type = ev.get("type").and_then(|x| x.as_str()).unwrap_or("");
                    if inner_type == "tool.call" && ts_ms > 0 {
                        let name = ev
                            .get("name")
                            .or_else(|| ev.get("toolCall").and_then(|tc| tc.get("name")))
                            .or_else(|| ev.get("call").and_then(|tc| tc.get("name")))
                            .and_then(|x| x.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("unknown")
                            .to_string();
                        tools.push(RawKimiTool {
                            session_id: id.clone(),
                            ts_ms,
                            name,
                        });
                        activities.push((ts_ms.div_euclid(1000), project.clone(), id.clone()));
                    } else if inner_type.contains("compact") && ts_ms > 0 {
                        events.push(RawKimiEvent {
                            ts_ms,
                            kind: KimiEventKind::Compaction,
                        });
                    }
                }
                "turn.step.interrupted" => {
                    if ts_ms > 0 {
                        let reason = v.get("reason").and_then(|x| x.as_str()).unwrap_or("error");
                        let kind = match reason {
                            "aborted" | "cancelled" | "interrupted" => KimiEventKind::Abort,
                            _ => KimiEventKind::Error,
                        };
                        events.push(RawKimiEvent { ts_ms, kind });
                    }
                }
                other if other.contains("compact") && ts_ms > 0 => {
                    events.push(RawKimiEvent {
                        ts_ms,
                        kind: KimiEventKind::Compaction,
                    });
                }
                _ => {}
            }
        }
    }

    if !read_any {
        return None;
    }

    Some(ParsedKimiSession {
        sig,
        id,
        project,
        title,
        start_ts_ms,
        assistants,
        prompts,
        tools,
        events,
        activities,
    })
}

pub fn sync_and_aggregate(
    cache: &mut HashMap<PathBuf, ParsedKimiSession>,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<KimiAggregateResult> {
    let home = home_dir().unwrap_or_default();
    let sessions_root = home.join(".kimi-code/sessions");

    if home.as_os_str().is_empty() || !sessions_root.exists() {
        let had_data = !cache.is_empty();
        cache.clear();
        if !force_reaggregate && !had_data {
            return None;
        }
        return Some(empty_result(today));
    }

    let Some(current_dirs) = list_session_dirs(&sessions_root) else {
        // 目录列举出错时保留原有缓存，避免瞬态失败清空数据
        return force_reaggregate.then(|| aggregate(cache.values(), pricing, today));
    };

    let seen_set: HashSet<PathBuf> = current_dirs.iter().map(|(p, _)| p.clone()).collect();
    let before_len = cache.len();
    cache.retain(|k, _| seen_set.contains(k));
    let mut changed = cache.len() != before_len;

    let mut proj_cache: HashMap<String, String> = HashMap::new();
    for (dir, wires) in current_dirs {
        let sig = session_sig(&dir, &wires);
        if cache.get(&dir).is_some_and(|c| c.sig == sig) {
            continue;
        }
        // 瞬态读取失败时保留旧缓存
        if let Some(parsed) = parse_session_dir(&dir, &wires, sig, &home, &mut proj_cache) {
            cache.insert(dir, parsed);
            changed = true;
        }
    }

    if !changed && !force_reaggregate {
        return None;
    }

    Some(aggregate(cache.values(), pricing, today))
}

pub fn aggregate<'a>(
    parsed_sessions: impl Iterator<Item = &'a ParsedKimiSession>,
    pricing: &PricingTable,
    today: NaiveDate,
) -> KimiAggregateResult {
    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut unified_events: Vec<UnifiedEvent> = Vec::new();

    #[derive(Default)]
    struct KimiUsageBucket {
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

    let mut usage_map: HashMap<(String, u32, String, String, String), KimiUsageBucket> =
        HashMap::new();
    let mut prompts_map: HashMap<(String, u32, String), u64> = HashMap::new();
    let mut tools_map: HashMap<(String, String, String), u64> = HashMap::new();
    let mut events_map: HashMap<String, (u64, u64, u64)> = HashMap::new();
    let mut session_days: HashSet<(String, String)> = HashSet::new();
    let mut activities: Vec<(i64, String, String)> = Vec::new();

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

    let mut sessions: HashMap<String, SessAcc> = HashMap::new();

    for ps in parsed_sessions {
        activities.extend(ps.activities.iter().cloned());
        let s = sessions.entry(ps.id.clone()).or_insert_with(|| SessAcc {
            id: ps.id.clone(),
            project: ps.project.clone(),
            title: ps.title.clone(),
            start_ts: ps.start_ts_ms.div_euclid(1000),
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
        });

        for p in &ps.prompts {
            let Some(dt) = Local.timestamp_millis_opt(p.ts_ms).single() else {
                continue;
            };
            let day_str = dt.format("%Y-%m-%d").to_string();
            *prompts_map
                .entry((day_str.clone(), dt.hour(), p.project.clone()))
                .or_insert(0) += 1;
            session_days.insert((day_str, p.session_id.clone()));
            s.prompts += 1;
        }

        for t in &ps.tools {
            let Some(dt) = Local.timestamp_millis_opt(t.ts_ms).single() else {
                continue;
            };
            let day_str = dt.format("%Y-%m-%d").to_string();
            *tools_map
                .entry((day_str, ps.project.clone(), t.name.clone()))
                .or_insert(0) += 1;
            s.tools += 1;
        }

        for ev in &ps.events {
            let Some(dt) = Local.timestamp_millis_opt(ev.ts_ms).single() else {
                continue;
            };
            let day_str = dt.format("%Y-%m-%d").to_string();
            let entry = events_map.entry(day_str).or_insert((0, 0, 0));
            match ev.kind {
                KimiEventKind::Compaction => entry.0 += 1,
                KimiEventKind::Abort => entry.1 += 1,
                KimiEventKind::Error => entry.2 += 1,
            }
        }

        for a in &ps.assistants {
            let Some(dt) = Local.timestamp_millis_opt(a.ts_ms).single() else {
                continue;
            };
            let day_str = dt.format("%Y-%m-%d").to_string();
            session_days.insert((day_str.clone(), a.session_id.clone()));

            let cb = match pricing.kimi_cost(
                &a.model,
                a.ts_ms,
                a.inp,
                a.cache_read,
                a.cache_write,
                a.output,
            ) {
                Some(b) => b,
                None => {
                    *unpriced.entry(a.model.clone()).or_insert(0) += 1;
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
            b.n += 1;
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

            s.reqs += 1;
            s.inp += a.inp;
            s.cr += a.cache_read;
            s.cw += a.cache_write;
            s.out += a.output;
            s.cost += cost;
            *s.models.entry(a.model.clone()).or_insert(0) += 1;
            *s.thinkings.entry(a.thinking.clone()).or_insert(0) += 1;
            let title = fallback_session_title(&s.title, &s.id);

            unified_events.push(UnifiedEvent {
                platform: "kimi",
                session: a.session_id.clone(),
                project: a.project.clone(),
                session_title: title,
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
    }

    let active_stats = compute_active_minutes(&mut activities);

    let mut valid_sessions: Vec<SessAcc> = sessions
        .into_values()
        .filter(|s| s.reqs > 0 || s.prompts > 0)
        .collect();
    valid_sessions.sort_by_key(|s| s.start_ts);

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
        think_score.insert("未记录".into(), 0);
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
            KimiUsageRow(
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
            KimiSessionRow {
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

    KimiAggregateResult {
        events: unified_events,
        detail: KimiDetail {
            first_day: first_day.format("%Y-%m-%d").to_string(),
            today: today.format("%Y-%m-%d").to_string(),
            day_count: (today - first_day).num_days() + 1,
            projects,
            models,
            thinkings,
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
    }
}

fn empty_result(today: NaiveDate) -> KimiAggregateResult {
    let ts = today.format("%Y-%m-%d").to_string();
    KimiAggregateResult {
        events: Vec::new(),
        detail: KimiDetail {
            first_day: ts.clone(),
            today: ts,
            day_count: 1,
            projects: Vec::new(),
            models: Vec::new(),
            thinkings: Vec::new(),
            tools: Vec::new(),
            usage: Vec::new(),
            prompts: Vec::new(),
            active: Vec::new(),
            tool_calls: Vec::new(),
            events: Vec::new(),
            session_days: Vec::new(),
            sessions: Vec::new(),
        },
        unpriced: BTreeMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_kimi_parse_session_pairs_wire_and_log_latency() {
        let dir = std::env::temp_dir().join(format!("tokenbar_kimi_ok_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("agents/main")).unwrap();
        fs::create_dir_all(dir.join("logs")).unwrap();

        fs::write(
            dir.join("state.json"),
            r#"{"id":"session_test","cwd":"/Users/alice/work/app","createdAt":1792777612282,"title":""}"#,
        )
        .unwrap();
        fs::write(
            dir.join("logs/kimi-code.log"),
            "2026-10-23T17:46:57.707Z INFO  llm response  turnStep=0.1 ttftMs=4808 streamDurationMs=543 outputTokens=151 serverDecodeMs=541\n",
        )
        .unwrap();
        let wire = concat!(
            r#"{"type":"turn.prompt","agentId":"main","input":[{"type":"text","text":"检查图片输入"}],"origin":{"kind":"user"},"time":1792777612300}"#,
            "\n",
            r#"{"type":"llm.request","agentId":"main","model":"kimi-k3.1-pro","modelAlias":"Kimi/kimi-k3.1-pro","thinkingEffort":"max","time":1792777612355}"#,
            "\n",
            r#"{"type":"usage.record","agentId":"main","model":"Kimi/kimi-k3.1-pro","usage":{"inputOther":2000,"output":151,"inputCacheRead":18000,"inputCacheCreation":0},"time":1792777617706}"#,
            "\n",
            r#"{"type":"context.append_loop_event","agentId":"main","event":{"type":"tool.call","name":"Read"},"time":1792777617800}"#,
            "\n",
            r#"{"type":"turn.step.interrupted","agentId":"main","reason":"error","time":1792777618000}"#,
            "\n"
        );
        fs::write(dir.join("agents/main/wire.jsonl"), wire).unwrap();

        let wires = collect_wire_files(&dir).unwrap();
        let sig = session_sig(&dir, &wires);
        let mut proj_cache = HashMap::new();
        let parsed = parse_session_dir(
            &dir,
            &wires,
            sig,
            Path::new("/Users/alice"),
            &mut proj_cache,
        )
        .unwrap();
        assert_eq!(parsed.id, "session_test");
        assert_eq!(parsed.project, "~/work/app");
        assert_eq!(parsed.title, "检查图片输入");
        assert_eq!(parsed.prompts.len(), 1);
        assert_eq!(parsed.tools.len(), 1);
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.assistants.len(), 1);
        let a = &parsed.assistants[0];
        assert_eq!(a.model, "kimi-k3.1-pro");
        assert_eq!(a.thinking, "max");
        assert_eq!(a.e2e_ms, Some(5351));
        assert_eq!(a.ttft_ms, Some(4808));
        assert_eq!(a.decode_ms, Some(541));

        let agg = aggregate(
            std::iter::once(&parsed),
            &PricingTable::default_table(),
            NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(),
        );
        assert!(agg.unpriced.is_empty());
        assert_eq!(agg.events.len(), 1);
        assert_eq!(agg.detail.events.len(), 1);
        assert_eq!(agg.detail.events[0].3, 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
