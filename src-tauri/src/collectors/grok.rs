//! Grok Build 终端版（`grok`）采集器。
//! 会话目录为 `~/.grok/sessions/<URL 编码的工作目录>/<会话 ID>/`：
//! `usage.json` 按轮次记录 Token 与请求数，`updates.jsonl` 记录每轮分模型 API 耗时、上下文压缩与子代理派生关系，
//! `events.jsonl` 记录提问、工具调用与回合中止/报错，`summary.json` 记录工作目录、标题、思考强度与会话类型。
//! 子代理会话（`subagent` / `subagent_resume` / `subagent_fork`）的用量已计入发起它的父会话，只采集其工具调用与运行事件。

use super::common::{file_meta_sig, read_dir_entries, read_text_if_exists, resolve_project_root};
use super::thinking_agent::{
    self, AgentEvent, AgentEventKind, AgentPrompt, AgentRecords, AgentRequest, AgentSession,
    AgentToolCall, ThinkingAgentAggregate, ThinkingAgentSpec,
};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, NaiveDate};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// `usage.json` 的 `endedAt` 与 `updates.jsonl` 的 `turn_completed` 配对容差（毫秒）
const TURN_MATCH_TOLERANCE_MS: i64 = 10_000;
/// 自动压缩可能紧邻写入 `auto_compact_completed` 与 `compaction_recorded`，该窗口内合并为一次
const COMPACTION_DEDUP_MS: i64 = 2_000;

const SPEC: ThinkingAgentSpec = ThinkingAgentSpec {
    platform: "grok",
    orphan_project: "未记录项目",
    cost: request_cost,
    tool_category,
};

fn request_cost(pricing: &PricingTable, a: &AgentRequest) -> Option<CostBreakdown> {
    pricing.grok_cost(
        &a.model,
        a.inp,
        a.cache_read,
        a.cache_write,
        a.output,
        a.requests,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrokSessionSig {
    pub summary: (u128, u64),
    pub usage: (u128, u64),
    pub events: (u128, u64),
    pub updates: (u128, u64),
    /// 仅当 `summary.json` 未提供标题且为非子代理会话时跟踪项目级 `prompt_history.jsonl` 签名
    pub prompt_history: Option<(u128, u64)>,
}

#[derive(Debug, Clone)]
pub struct ParsedGrokSession {
    pub sig: GrokSessionSig,
    pub session_id: String,
    pub is_subagent: bool,
    pub parent_session_id: Option<String>,
    pub spawned_subagents: Vec<String>,
    pub records: AgentRecords,
}

/// 本地模型 ID 带 `-build` 后缀（如 `grok-4.7-build`、`grok-4.7-build-fast`），去掉后与官方 API 模型名一致
fn normalize_grok_model(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    if lower.is_empty() {
        return "未知模型".into();
    }
    lower.replace("-build", "")
}

fn normalize_thinking(effort: Option<&str>) -> String {
    match effort.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => raw.to_lowercase(),
        None => "未记录".into(),
    }
}

fn is_subagent_kind(kind: Option<&str>) -> bool {
    matches!(kind, Some("subagent" | "subagent_resume" | "subagent_fork"))
}

fn tool_category(name: &str) -> &'static str {
    if name.starts_with("mcp_") || name.starts_with("mcp__") {
        return "MCP 工具";
    }
    match name {
        "run_terminal_command"
        | "get_command_or_subagent_output"
        | "kill_command_or_subagent"
        | "monitor" => "命令行",
        "read_file" | "list_dir" | "grep" | "search_tool" => "读文件与搜索",
        "search_replace" | "write" => "改文件",
        "web_fetch" | "web_search" => "联网",
        "spawn_subagent" | "todo_write" | "workflow" | "scheduler_create" | "scheduler_delete"
        | "scheduler_list" | "enter_plan_mode" | "exit_plan_mode" | "ask_user_question" => {
            "代理与任务"
        }
        "image_gen" | "image_edit" | "image_to_video" | "reference_to_video" => "图像与视频",
        _ => "其他",
    }
}

fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// 读取可能不存在的 JSON 对象文件：文件不存在返回 `Some(None)`；
/// 读取出错、内容为空或解析失败（如写入中途的半截 JSON）返回 `None`，由调用方保留旧缓存
fn read_json_if_exists(path: &Path) -> Option<Option<Value>> {
    let Some(text) = read_text_if_exists(path)? else {
        return Some(None);
    };
    if text.trim().is_empty() {
        return None;
    }
    serde_json::from_str::<Value>(&text)
        .ok()
        .filter(Value::is_object)
        .map(Some)
}

/// 列出 `工作目录/会话` 两级目录下带 `summary.json` 的会话目录；任一层列举出错时返回 `None`
fn list_session_dirs(sessions_root: &Path) -> Option<Vec<PathBuf>> {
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
            // 权限等读取错误不能当作文件不存在，否则会话会被移出缓存
            match fs::metadata(sp.join("summary.json")) {
                Ok(m) if m.is_file() => dirs.push(sp),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
    }
    dirs.sort();
    Some(dirs)
}

fn base_session_sig(session_dir: &Path) -> GrokSessionSig {
    GrokSessionSig {
        summary: file_meta_sig(&session_dir.join("summary.json")),
        usage: file_meta_sig(&session_dir.join("usage.json")),
        events: file_meta_sig(&session_dir.join("events.jsonl")),
        updates: file_meta_sig(&session_dir.join("updates.jsonl")),
        prompt_history: None,
    }
}

fn sig_unchanged(cached: &GrokSessionSig, base: &GrokSessionSig, session_dir: &Path) -> bool {
    if cached.summary != base.summary
        || cached.usage != base.usage
        || cached.events != base.events
        || cached.updates != base.updates
    {
        return false;
    }
    match cached.prompt_history {
        None => true,
        Some(prev) => {
            let cur = session_dir
                .parent()
                .map(|p| file_meta_sig(&p.join("prompt_history.jsonl")))
                .unwrap_or((0, 0));
            cur == prev
        }
    }
}

struct EventsParse {
    first_turn_ms: Option<i64>,
    prompts: Vec<i64>,
    tools: Vec<(i64, String)>,
    events: Vec<AgentEvent>,
    activity_ms: Vec<i64>,
}

fn parse_events(text: &str) -> EventsParse {
    let mut out = EventsParse {
        first_turn_ms: None,
        prompts: Vec::new(),
        tools: Vec::new(),
        events: Vec::new(),
        activity_ms: Vec::new(),
    };

    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(ts) = v
            .get("ts")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_ms)
        else {
            continue;
        };
        let ev_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        match ev_type {
            "turn_started" => {
                out.first_turn_ms.get_or_insert(ts);
                out.prompts.push(ts);
                out.activity_ms.push(ts);
            }
            "tool_started" => {
                let name = v
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown");
                out.tools.push((ts, name.to_string()));
                out.activity_ms.push(ts);
            }
            "turn_ended" => {
                match v.get("outcome").and_then(Value::as_str) {
                    Some("cancelled") => out.events.push(AgentEvent {
                        ts_ms: ts,
                        kind: AgentEventKind::Abort,
                    }),
                    Some("error") => out.events.push(AgentEvent {
                        ts_ms: ts,
                        kind: AgentEventKind::Error,
                    }),
                    _ => {}
                }
                out.activity_ms.push(ts);
            }
            _ => {}
        }
    }
    out
}

/// `updates.jsonl` 中每轮 `turn_completed` 携带的精确 API 耗时（含子代理耗时）
struct TurnApiDuration {
    ts_ms: i64,
    total_ms: Option<u64>,
    by_model_ms: HashMap<String, u64>,
    matched: bool,
}

struct UpdatesParse {
    turn_durations: Vec<TurnApiDuration>,
    compactions: Vec<AgentEvent>,
    spawned_subagents: Vec<String>,
}

fn parse_update_ts_ms(v: &Value) -> Option<i64> {
    v.get("timestamp_us")
        .and_then(Value::as_i64)
        .map(|us| us.div_euclid(1000))
        .or_else(|| {
            v.get("timestamp")
                .and_then(Value::as_i64)
                .map(|s| s.saturating_mul(1000))
        })
}

fn parse_updates(text: &str) -> UpdatesParse {
    let mut out = UpdatesParse {
        turn_durations: Vec::new(),
        compactions: Vec::new(),
        spawned_subagents: Vec::new(),
    };
    let mut seen_subagents: HashSet<String> = HashSet::new();
    let mut last_compact_ts: Option<i64> = None;

    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(update) = v.pointer("/params/update") else {
            continue;
        };
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        match kind {
            "turn_completed" => {
                let Some(ts_ms) = parse_update_ts_ms(&v) else {
                    continue;
                };
                let Some(usage) = update.get("usage") else {
                    continue;
                };
                let total_ms = usage
                    .get("apiDurationMs")
                    .and_then(Value::as_u64)
                    .filter(|&ms| ms > 0);
                let mut by_model_ms = HashMap::new();
                if let Some(map) = usage.get("modelUsage").and_then(Value::as_object) {
                    for (model, mu) in map {
                        if let Some(ms) = mu
                            .get("apiDurationMs")
                            .and_then(Value::as_u64)
                            .filter(|&ms| ms > 0)
                        {
                            by_model_ms.insert(model.clone(), ms);
                        }
                    }
                }
                if total_ms.is_some() || !by_model_ms.is_empty() {
                    out.turn_durations.push(TurnApiDuration {
                        ts_ms,
                        total_ms,
                        by_model_ms,
                        matched: false,
                    });
                }
            }
            "auto_compact_completed" | "compaction_recorded" => {
                if let Some(ts_ms) = parse_update_ts_ms(&v) {
                    let dup = last_compact_ts
                        .is_some_and(|prev| (ts_ms - prev).abs() <= COMPACTION_DEDUP_MS);
                    if !dup {
                        last_compact_ts = Some(ts_ms);
                        out.compactions.push(AgentEvent {
                            ts_ms,
                            kind: AgentEventKind::Compaction,
                        });
                    }
                }
            }
            "subagent_spawned" | "subagent_finished" => {
                let child_id = update
                    .get("child_session_id")
                    .or_else(|| update.get("subagent_id"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                if let Some(cid) = child_id {
                    if seen_subagents.insert(cid.to_string()) {
                        out.spawned_subagents.push(cid.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// 在未匹配的 `turn_completed` 记录中选取与 `ended_ms` 时间差最小且在容差内的一条
fn match_turn_duration(
    durations: &mut [TurnApiDuration],
    ended_ms: i64,
) -> Option<&TurnApiDuration> {
    let best_idx = durations
        .iter()
        .enumerate()
        .filter(|(_, d)| !d.matched)
        .filter_map(|(i, d)| {
            let diff = (d.ts_ms - ended_ms).abs();
            (diff <= TURN_MATCH_TOLERANCE_MS).then_some((i, diff))
        })
        .min_by_key(|&(_, diff)| diff)
        .map(|(i, _)| i)?;
    durations[best_idx].matched = true;
    Some(&durations[best_idx])
}

/// 从项目级 `prompt_history.jsonl` 取该会话的首条提问作为标题
fn first_prompt_title(history: &str, session_id: &str) -> Option<String> {
    history.lines().find_map(|line| {
        let v = serde_json::from_str::<Value>(line.trim()).ok()?;
        if v.get("session_id").and_then(Value::as_str) != Some(session_id)
            || v.get("is_bash").and_then(Value::as_bool) == Some(true)
        {
            return None;
        }
        let text = v.get("prompt").and_then(Value::as_str)?;
        let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!clean.is_empty()).then(|| clean.chars().take(60).collect())
    })
}

/// 单次扫描内缓存项目级 `prompt_history.jsonl` 内容，避免同一工作目录下多个无标题会话重复读盘
type PromptHistoryCache = HashMap<PathBuf, Option<((u128, u64), Option<String>)>>;

fn load_prompt_history<'a>(
    ws_dir: &Path,
    cache: &'a mut PromptHistoryCache,
) -> Option<((u128, u64), Option<&'a str>)> {
    if !cache.contains_key(ws_dir) {
        let path = ws_dir.join("prompt_history.jsonl");
        let sig = file_meta_sig(&path);
        let loaded = read_text_if_exists(&path).map(|text| (sig, text));
        cache.insert(ws_dir.to_path_buf(), loaded);
    }
    cache
        .get(ws_dir)
        .and_then(|entry| entry.as_ref())
        .map(|(sig, text)| (*sig, text.as_deref()))
}

/// 单个模型在一轮内的用量；`inputTokens` 含缓存读与缓存写
struct ModelUsage {
    model: String,
    input_total: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    model_calls: u64,
}

fn read_model_usage(model: &str, u: &Value) -> ModelUsage {
    let num = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    ModelUsage {
        model: model.to_string(),
        input_total: num("inputTokens"),
        cache_read: num("cachedReadTokens"),
        cache_write: num("cacheCreationTokens"),
        output: num("outputTokens"),
        model_calls: num("modelCalls"),
    }
}

/// 一轮的分模型用量，按模型名排序；旧版缺少 `modelUsage` 时按主模型记整轮用量
fn turn_model_usages(turn: &Value) -> Vec<ModelUsage> {
    if let Some(map) = turn.get("modelUsage").and_then(Value::as_object) {
        let mut list: Vec<ModelUsage> = map
            .iter()
            .map(|(model, u)| read_model_usage(model, u))
            .collect();
        list.sort_by(|a, b| a.model.cmp(&b.model));
        return list;
    }
    let model = turn
        .get("primaryModelId")
        .and_then(Value::as_str)
        .unwrap_or("");
    vec![read_model_usage(model, turn)]
}

pub fn parse_session_dir(
    session_dir: &Path,
    mut sig: GrokSessionSig,
    home: &Path,
    proj_cache: &mut HashMap<String, String>,
    prompt_history_cache: &mut PromptHistoryCache,
) -> Option<ParsedGrokSession> {
    // 任一文件读取失败或 JSON 写入半截时返回 None，由调用方保留上次的完整结果
    let summary = read_json_if_exists(&session_dir.join("summary.json"))??;
    let usage = read_json_if_exists(&session_dir.join("usage.json"))?;
    let events_text = read_text_if_exists(&session_dir.join("events.jsonl"))?.unwrap_or_default();
    let updates_text = read_text_if_exists(&session_dir.join("updates.jsonl"))?.unwrap_or_default();

    let id = summary
        .pointer("/info/id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            session_dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let cwd = summary
        .pointer("/info/cwd")
        .and_then(Value::as_str)
        .unwrap_or("");
    let project = resolve_project_root(cwd, home, proj_cache);
    let is_subagent = is_subagent_kind(summary.get("session_kind").and_then(Value::as_str));
    let parent_session_id = summary
        .get("parent_session_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let thinking = normalize_thinking(summary.get("reasoning_effort").and_then(Value::as_str));

    let mut title = ["generated_title", "session_summary"]
        .iter()
        .filter_map(|k| summary.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    if title.is_empty() && !is_subagent {
        if let Some(parent) = session_dir.parent() {
            let (ph_sig, history) = load_prompt_history(parent, prompt_history_cache)?;
            sig.prompt_history = Some(ph_sig);
            if let Some(text) = history {
                title = first_prompt_title(text, &id).unwrap_or_default();
            }
        }
    }

    let mut ev = parse_events(&events_text);
    let mut updates = parse_updates(&updates_text);
    ev.events.extend(updates.compactions);

    let start_ts_ms = summary
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_ms)
        .or(ev.first_turn_ms)
        .unwrap_or(0);

    let mut activities: Vec<(i64, String, String)> = ev
        .activity_ms
        .iter()
        .map(|&ms| (ms.div_euclid(1000), project.clone(), id.clone()))
        .collect();
    let tools = ev
        .tools
        .iter()
        .map(|(ts_ms, name)| AgentToolCall {
            session_id: id.clone(),
            ts_ms: *ts_ms,
            name: name.clone(),
        })
        .collect();

    let mut requests = Vec::new();
    let mut prompts = Vec::new();
    if !is_subagent {
        prompts = ev
            .prompts
            .iter()
            .map(|&ts_ms| AgentPrompt {
                session_id: id.clone(),
                ts_ms,
                project: project.clone(),
            })
            .collect();

        if let Some(usage_val) = usage {
            for turn in usage_val
                .get("turns")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(ended_ms) = turn
                    .get("endedAt")
                    .and_then(Value::as_str)
                    .and_then(parse_rfc3339_ms)
                else {
                    continue;
                };
                let duration = match_turn_duration(&mut updates.turn_durations, ended_ms);
                let model_usages = turn_model_usages(turn);
                let single_model = model_usages.len() == 1;

                for mu in model_usages {
                    if mu.input_total == 0 && mu.output == 0 {
                        continue;
                    }
                    let calls = mu.model_calls.max(1);
                    let e2e_ms = duration
                        .and_then(|d| {
                            d.by_model_ms
                                .get(&mu.model)
                                .copied()
                                .or_else(|| single_model.then_some(d.total_ms).flatten())
                        })
                        .filter(|&ms| ms > 0);
                    // 本地会话文件没有可靠的逐次首字/纯解码时间戳（events.jsonl 的 first_token 在推理模型上滞后），
                    // 仅记录来自 updates.jsonl 的精确端到端 API 耗时，避免失真速度污染统计
                    requests.push(AgentRequest {
                        session_id: id.clone(),
                        requests: calls,
                        ts_ms: ended_ms,
                        project: project.clone(),
                        model: normalize_grok_model(&mu.model),
                        thinking: thinking.clone(),
                        inp: mu
                            .input_total
                            .saturating_sub(mu.cache_read.saturating_add(mu.cache_write)),
                        cache_read: mu.cache_read,
                        cache_write: mu.cache_write,
                        output: mu.output,
                        e2e_ms,
                        decode_ms: None,
                        ttft_ms: None,
                    });
                }
                activities.push((ended_ms.div_euclid(1000), project.clone(), id.clone()));
            }
        }
    }

    Some(ParsedGrokSession {
        sig,
        session_id: id.clone(),
        is_subagent,
        parent_session_id,
        spawned_subagents: updates.spawned_subagents,
        records: AgentRecords {
            sessions: vec![AgentSession {
                id,
                project,
                title,
                start_ts_ms,
            }],
            requests,
            prompts,
            tools,
            events: ev.events,
            activities,
        },
    })
}

pub fn sync_and_aggregate(
    cache: &mut HashMap<PathBuf, ParsedGrokSession>,
    home: &Path,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<ThinkingAgentAggregate> {
    if home.as_os_str().is_empty() {
        let had_data = !cache.is_empty();
        cache.clear();
        if !force_reaggregate && !had_data {
            return None;
        }
        return Some(aggregate(cache, pricing, today));
    }

    let Some(current_dirs) = list_session_dirs(&home.join(".grok/sessions")) else {
        // 目录列举出错时保留原有缓存，避免瞬态失败清空数据
        return force_reaggregate.then(|| aggregate(cache, pricing, today));
    };

    let seen_set: HashSet<&PathBuf> = current_dirs.iter().collect();
    let before_len = cache.len();
    cache.retain(|k, _| seen_set.contains(k));
    let mut changed = cache.len() != before_len;

    let mut proj_cache: HashMap<String, String> = HashMap::new();
    let mut prompt_history_cache: PromptHistoryCache = HashMap::new();
    for dir in &current_dirs {
        let base = base_session_sig(dir);
        if cache
            .get(dir)
            .is_some_and(|c| sig_unchanged(&c.sig, &base, dir))
        {
            continue;
        }
        // 瞬态读取或半截 JSON 解析失败时保留旧缓存
        if let Some(parsed) =
            parse_session_dir(dir, base, home, &mut proj_cache, &mut prompt_history_cache)
        {
            cache.insert(dir.clone(), parsed);
            changed = true;
        }
    }

    if !changed && !force_reaggregate {
        return None;
    }

    Some(aggregate(cache, pricing, today))
}

/// 沿子代理派生链向上解析到顶层非子代理父会话，带深度上限防止环路
fn resolve_primary_parent<'a>(
    sid: &'a str,
    primary_ids: &HashSet<&str>,
    parent_map: &HashMap<&'a str, &'a str>,
) -> Option<&'a str> {
    let mut cur = sid;
    for _ in 0..8 {
        let next = *parent_map.get(cur)?;
        if primary_ids.contains(next) {
            return Some(next);
        }
        if next == cur {
            break;
        }
        cur = next;
    }
    None
}

fn aggregate(
    cache: &HashMap<PathBuf, ParsedGrokSession>,
    pricing: &PricingTable,
    today: NaiveDate,
) -> ThinkingAgentAggregate {
    let mut primary_ids: HashSet<&str> = HashSet::new();
    let mut parent_map: HashMap<&str, &str> = HashMap::new();

    for p in cache.values() {
        if !p.is_subagent {
            primary_ids.insert(p.session_id.as_str());
        }
        for child_id in &p.spawned_subagents {
            parent_map.insert(child_id.as_str(), p.session_id.as_str());
        }
    }
    for p in cache.values() {
        if p.is_subagent {
            if let Some(ref pid) = p.parent_session_id {
                parent_map
                    .entry(p.session_id.as_str())
                    .or_insert(pid.as_str());
            }
        }
    }

    // 子代理的工具调用与活跃事件归属到其已知父会话，保证会话表的工具列与工具排行总数一致
    let mut borrowed: Vec<&AgentRecords> = Vec::with_capacity(cache.len());
    let mut remapped: Vec<AgentRecords> = Vec::new();
    for p in cache.values() {
        if p.is_subagent {
            if let Some(parent_id) =
                resolve_primary_parent(&p.session_id, &primary_ids, &parent_map)
            {
                let tools = p
                    .records
                    .tools
                    .iter()
                    .map(|t| AgentToolCall {
                        session_id: parent_id.to_string(),
                        ts_ms: t.ts_ms,
                        name: t.name.clone(),
                    })
                    .collect();
                let activities = p
                    .records
                    .activities
                    .iter()
                    .map(|(ts, proj, _)| (*ts, proj.clone(), parent_id.to_string()))
                    .collect();
                remapped.push(AgentRecords {
                    sessions: Vec::new(),
                    requests: Vec::new(),
                    prompts: Vec::new(),
                    tools,
                    events: p.records.events.clone(),
                    activities,
                });
                continue;
            }
        }
        borrowed.push(&p.records);
    }

    thinking_agent::aggregate(
        &SPEC,
        borrowed.into_iter().chain(remapped.iter()),
        pricing,
        today,
    )
}

#[cfg(test)]
pub(crate) mod fixture {
    use serde_json::json;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn iso(ms: i64) -> String {
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    fn write_lines(path: &Path, lines: &[serde_json::Value]) {
        let body: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        fs::write(path, body.join("\n") + "\n").unwrap();
    }

    /// 写入一个父会话与它发起的子代理会话：父会话一轮两次模型调用加一次子代理调用，
    /// 子代理用量已计入父会话，`updates.jsonl` 携带精确的 `apiDurationMs`、子代理关联与上下文压缩。返回父会话目录
    pub fn write_sessions(sessions_root: &Path, cwd: &str, t: i64) -> PathBuf {
        let ws = sessions_root.join(cwd.replace('/', "%2F"));
        let parent = ws.join("sess-parent");
        let child = ws.join("sess-child");
        fs::create_dir_all(&parent).unwrap();
        fs::create_dir_all(&child).unwrap();

        fs::write(
            parent.join("summary.json"),
            json!({"info": {"id": "sess-parent", "cwd": cwd}, "created_at": iso(t), "session_kind": "interactive", "reasoning_effort": "high", "generated_title": ""}).to_string(),
        )
        .unwrap();
        write_lines(
            &ws.join("prompt_history.jsonl"),
            &[
                json!({"timestamp": iso(t), "session_id": "sess-parent", "prompt": "  修复登录\n页面  ", "is_bash": false}),
            ],
        );
        write_lines(
            &parent.join("events.jsonl"),
            &[
                json!({"ts": iso(t + 100), "type": "turn_started", "turn_number": 0}),
                json!({"ts": iso(t + 3_210), "type": "tool_started", "tool_name": "spawn_subagent"}),
                json!({"ts": iso(t + 8_010), "type": "turn_ended", "outcome": "completed"}),
                json!({"ts": iso(t + 9_000), "type": "turn_started", "turn_number": 1}),
                json!({"ts": iso(t + 9_500), "type": "turn_ended", "outcome": "cancelled"}),
            ],
        );
        write_lines(
            &parent.join("updates.jsonl"),
            &[
                json!({
                    "timestamp": (t + 3_220) / 1000,
                    "timestamp_us": (t + 3_220) * 1000,
                    "params": {
                        "sessionId": "sess-parent",
                        "update": {
                            "sessionUpdate": "subagent_spawned",
                            "subagent_id": "sess-child",
                            "parent_session_id": "sess-parent"
                        }
                    }
                }),
                json!({
                    "timestamp": (t + 7_500) / 1000,
                    "timestamp_us": (t + 7_500) * 1000,
                    "params": {
                        "sessionId": "sess-parent",
                        "update": {"sessionUpdate": "auto_compact_completed"}
                    }
                }),
                // 2 秒内紧随的 compaction_recorded 属于同一次自动压缩，应合并去重
                json!({
                    "timestamp": (t + 7_600) / 1000,
                    "timestamp_us": (t + 7_600) * 1000,
                    "params": {
                        "sessionId": "sess-parent",
                        "update": {"sessionUpdate": "compaction_recorded"}
                    }
                }),
                json!({
                    "timestamp": (t + 8_040) / 1000,
                    "timestamp_us": (t + 8_040) * 1000,
                    "params": {
                        "sessionId": "sess-parent",
                        "update": {
                            "sessionUpdate": "turn_completed",
                            "usage": {
                                "apiDurationMs": 6_650,
                                "modelUsage": {
                                    "grok-4.7-build": {"apiDurationMs": 6_650}
                                }
                            }
                        }
                    }
                }),
            ],
        );
        let model_usage = json!({"grok-4.7-build": {"inputTokens": 53_091, "outputTokens": 356, "cachedReadTokens": 31_872, "cacheCreationTokens": 0, "modelCalls": 3}});
        fs::write(
            parent.join("usage.json"),
            json!({"turns": [{"turnNumber": 1, "endedAt": iso(t + 8_030), "primaryModelId": "grok-4.7-build", "modelCalls": 3, "modelUsage": model_usage}]}).to_string(),
        )
        .unwrap();

        fs::write(
            child.join("summary.json"),
            json!({"info": {"id": "sess-child", "cwd": cwd}, "created_at": iso(t + 3_300), "session_kind": "subagent", "reasoning_effort": "high"}).to_string(),
        )
        .unwrap();
        write_lines(
            &child.join("events.jsonl"),
            &[
                json!({"ts": iso(t + 3_400), "type": "turn_started", "turn_number": 0}),
                json!({"ts": iso(t + 3_500), "type": "tool_started", "tool_name": "read_file"}),
                json!({"ts": iso(t + 4_500), "type": "turn_ended", "outcome": "completed"}),
            ],
        );
        fs::write(
            child.join("usage.json"),
            json!({"turns": [{"turnNumber": 1, "endedAt": iso(t + 4_520), "primaryModelId": "grok-4.7-build", "modelUsage": {"grok-4.7-build": {"inputTokens": 12_715, "outputTokens": 48, "cachedReadTokens": 1_792, "cacheCreationTokens": 0, "modelCalls": 1}}}]}).to_string(),
        )
        .unwrap();
        parent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn verify_grok_parses_turn_usage_subagent_rollup_and_compaction() {
        let root = std::env::temp_dir().join(format!("tokenbar_grok_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let t = 1_796_614_952_000;
        fixture::write_sessions(&root, "/Users/alice/work/app", t);

        let home = Path::new("/Users/alice");
        let dirs = list_session_dirs(&root).unwrap();
        assert_eq!(dirs.len(), 2);
        let mut proj_cache = HashMap::new();
        let mut ph_cache = PromptHistoryCache::new();
        let mut cache = HashMap::new();
        for dir in &dirs {
            let parsed = parse_session_dir(
                dir,
                base_session_sig(dir),
                home,
                &mut proj_cache,
                &mut ph_cache,
            )
            .unwrap();
            cache.insert(dir.clone(), parsed);
        }

        let parent = cache
            .values()
            .find(|p| p.session_id == "sess-parent")
            .unwrap();
        let rec = &parent.records;
        assert_eq!(rec.sessions[0].project, "~/work/app");
        assert_eq!(rec.sessions[0].title, "修复登录 页面");
        assert_eq!(rec.prompts.len(), 2);
        assert_eq!(rec.tools.len(), 1);
        // 1 次回合中止 + 1 次去重后的上下文压缩
        assert_eq!(rec.events.len(), 2);
        assert_eq!(rec.requests.len(), 1);
        let a = &rec.requests[0];
        assert_eq!(a.model, "grok-4.7");
        assert_eq!(a.thinking, "high");
        assert_eq!(a.requests, 3);
        assert_eq!(a.inp, 53_091 - 31_872);
        assert_eq!(a.cache_read, 31_872);
        assert_eq!(a.output, 356);
        assert_eq!(a.ts_ms, t + 8_030);
        // 端到端耗时取自 updates.jsonl 的 apiDurationMs（含子代理耗时），不再伪造失真的纯解码与 TTFT
        assert_eq!(a.e2e_ms, Some(6_650));
        assert_eq!(a.decode_ms, None);
        assert_eq!(a.ttft_ms, None);

        let child = cache
            .values()
            .find(|p| p.session_id == "sess-child")
            .unwrap();
        assert!(child.is_subagent);
        assert!(child.records.requests.is_empty());
        assert!(child.records.prompts.is_empty());
        assert_eq!(child.records.tools.len(), 1);

        let agg = aggregate(
            &cache,
            &PricingTable::default_table(),
            NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
        );
        assert!(agg.unpriced.is_empty());
        assert_eq!(agg.summary.recent_events.len(), 1);
        assert_eq!(agg.summary.recent_events[0].1.requests, 3);
        assert_eq!(agg.summary.recent_events[0].1.e2e_ms, Some(6_650));
        assert_eq!(agg.detail.sessions.len(), 1);
        assert_eq!(agg.detail.sessions[0].reqs, 3);
        // 子代理工具归属父会话，会话明细工具数与全局工具明细一致
        assert_eq!(agg.detail.sessions[0].tools, 2);
        assert_eq!(agg.detail.tool_calls.len(), 2);
        assert_eq!(agg.detail.events, vec![(0, 1, 1, 0)]);
        assert_eq!(agg.detail.usage[0].5, 3);
        assert_eq!(agg.detail.usage[0].tps_sample(), (356, 6_650));
        // 官方单价 $2 / $0.5 / $6：21219×2 + 31872×0.5 + 356×6 = 60510 微美元
        assert!((agg.summary.recent_events[0].1.cost - 0.06051).abs() < 1e-9);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_grok_handles_subagent_variants_partial_json_and_prompt_title_refresh() {
        let root = std::env::temp_dir().join(format!("tokenbar_grok_edge_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let t = 1_796_614_952_000;
        let home = root.join("home");
        let sessions_root = home.join(".grok/sessions");
        let cwd = home.join("work/app").to_string_lossy().into_owned();
        let parent = fixture::write_sessions(&sessions_root, &cwd, t);
        let ws = parent.parent().unwrap();

        // 1. 额外写入 subagent_resume 与 subagent_fork，均不得重复计入 Token 与请求
        for (sid, kind) in [
            ("sess-resumed", "subagent_resume"),
            ("sess-forked", "subagent_fork"),
        ] {
            let dir = ws.join(sid);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("summary.json"),
                json!({
                    "info": {"id": sid, "cwd": cwd},
                    "created_at": "2026-12-07T03:43:00.000Z",
                    "session_kind": kind,
                    "parent_session_id": "sess-parent",
                    "reasoning_effort": "high"
                })
                .to_string(),
            )
            .unwrap();
            fs::write(
                dir.join("usage.json"),
                json!({"turns": [{"turnNumber": 1, "endedAt": "2026-12-07T03:43:10.000Z", "primaryModelId": "grok-4.7-build", "modelUsage": {"grok-4.7-build": {"inputTokens": 9_999, "outputTokens": 100, "cachedReadTokens": 0, "cacheCreationTokens": 0, "modelCalls": 1}}}]}).to_string(),
            )
            .unwrap();
        }

        // 先删掉 prompt_history.jsonl，验证后续补写后无标题会话会自动刷新标题
        let ph_path = ws.join("prompt_history.jsonl");
        let orig_ph = fs::read_to_string(&ph_path).unwrap();
        fs::remove_file(&ph_path).unwrap();

        let pricing = PricingTable::default_table();
        let today = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let mut cache = HashMap::new();
        let agg1 = sync_and_aggregate(&mut cache, &home, &pricing, today, true).unwrap();
        assert_eq!(agg1.summary.recent_events.len(), 1);
        assert_eq!(agg1.summary.recent_events[0].1.requests, 3);
        assert_eq!(agg1.detail.sessions.len(), 1);
        assert_eq!(agg1.detail.sessions[0].title, "sess-parent");

        // 2. 补写 prompt_history.jsonl 后即使会话内文件未变，也能触发重解析并拿到首条提问标题
        fs::write(&ph_path, orig_ph).unwrap();
        let agg2 = sync_and_aggregate(&mut cache, &home, &pricing, today, false).unwrap();
        assert_eq!(agg2.detail.sessions[0].title, "修复登录 页面");

        // 3. usage.json 写入半截 JSON 时返回 None 并保留原有完整缓存，不得把 Token 清零
        let orig_usage = fs::read_to_string(parent.join("usage.json")).unwrap();
        fs::write(parent.join("usage.json"), "{\"turns\": [").unwrap();
        assert!(sync_and_aggregate(&mut cache, &home, &pricing, today, false).is_none());
        let agg_partial = sync_and_aggregate(&mut cache, &home, &pricing, today, true).unwrap();
        assert_eq!(agg_partial.summary.recent_events.len(), 1);
        assert_eq!(
            agg_partial.summary.recent_events[0].1.input
                + agg_partial.summary.recent_events[0].1.cache_read,
            53_091
        );

        // 4. summary.json 为空文件时同样保留缓存
        fs::write(parent.join("usage.json"), orig_usage).unwrap();
        fs::write(parent.join("summary.json"), "").unwrap();
        let agg_empty = sync_and_aggregate(&mut cache, &home, &pricing, today, true).unwrap();
        assert_eq!(agg_empty.summary.recent_events.len(), 1);
        assert_eq!(agg_empty.detail.sessions[0].reqs, 3);

        assert_eq!(normalize_grok_model("grok-4.7-build-fast"), "grok-4.7-fast");
        assert_eq!(tool_category("run_terminal_command"), "命令行");

        let _ = fs::remove_dir_all(&root);
    }
}
