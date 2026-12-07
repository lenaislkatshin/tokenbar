//! Grok Build 终端版（`grok`）采集器。
//! 会话目录为 `~/.grok/sessions/<URL 编码的工作目录>/<会话 ID>/`：
//! `usage.json` 按轮次记录 Token 与请求数，`events.jsonl` 记录轮次、模型调用阶段与工具事件，
//! `summary.json` 记录工作目录、标题、思考强度与会话类型。
//! 子代理会话（`session_kind = "subagent"`）的用量已计入发起它的父会话，只采集其工具调用。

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
}

#[derive(Debug, Clone)]
pub struct ParsedGrokSession {
    pub sig: GrokSessionSig,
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

fn session_sig(session_dir: &Path) -> GrokSessionSig {
    GrokSessionSig {
        summary: file_meta_sig(&session_dir.join("summary.json")),
        usage: file_meta_sig(&session_dir.join("usage.json")),
        events: file_meta_sig(&session_dir.join("events.jsonl")),
    }
}

/// 一轮提问在 `events.jsonl` 中的耗时：每次模型调用从等待模型到输出结束计入端到端耗时，
/// 从首个 Token 到输出结束计入纯解码耗时
#[derive(Debug, Default)]
struct TurnTiming {
    start_ms: i64,
    model_calls: u64,
    e2e_ms: u64,
    decode_ms: u64,
    ttft_sum_ms: u64,
    ttft_n: u64,
    matched: bool,
}

#[derive(Default)]
struct CallClock {
    wait_start: Option<i64>,
    stream_start: Option<i64>,
}

impl CallClock {
    /// 当前模型调用的输出结束，累加到所在轮次
    fn close(&mut self, ts: i64, turn: Option<&mut TurnTiming>) {
        if let (Some(wait), Some(stream), Some(t)) = (self.wait_start, self.stream_start, turn) {
            if ts >= stream {
                t.e2e_ms += (ts - wait) as u64;
                t.decode_ms += (ts - stream) as u64;
            }
        }
        self.wait_start = None;
        self.stream_start = None;
    }
}

struct EventsParse {
    turns: Vec<TurnTiming>,
    prompts: Vec<i64>,
    tools: Vec<(i64, String)>,
    events: Vec<AgentEvent>,
    activity_ms: Vec<i64>,
}

fn parse_events(text: &str) -> EventsParse {
    let mut out = EventsParse {
        turns: Vec::new(),
        prompts: Vec::new(),
        tools: Vec::new(),
        events: Vec::new(),
        activity_ms: Vec::new(),
    };
    let mut clock = CallClock::default();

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
                clock.close(ts, out.turns.last_mut());
                out.turns.push(TurnTiming {
                    start_ms: ts,
                    ..TurnTiming::default()
                });
                out.prompts.push(ts);
                out.activity_ms.push(ts);
            }
            "loop_started" => {
                clock.close(ts, out.turns.last_mut());
                clock.wait_start = Some(ts);
            }
            "phase_changed" => {
                let phase = v.get("phase").and_then(Value::as_str).unwrap_or("");
                if phase == "waiting_for_model" {
                    if clock.stream_start.is_some() {
                        clock.close(ts, out.turns.last_mut());
                    }
                    clock.wait_start = Some(ts);
                } else if !phase.starts_with("streaming") {
                    clock.close(ts, out.turns.last_mut());
                }
            }
            "first_token" => {
                if let (Some(wait), None) = (clock.wait_start, clock.stream_start) {
                    clock.stream_start = Some(ts);
                    if let Some(t) = out.turns.last_mut() {
                        t.model_calls += 1;
                        if ts >= wait {
                            t.ttft_sum_ms += (ts - wait) as u64;
                            t.ttft_n += 1;
                        }
                    }
                }
            }
            "tool_started" => {
                clock.close(ts, out.turns.last_mut());
                let name = v
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown");
                out.tools.push((ts, name.to_string()));
                out.activity_ms.push(ts);
            }
            "turn_ended" => {
                clock.close(ts, out.turns.last_mut());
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
            other if other.contains("compact") => out.events.push(AgentEvent {
                ts_ms: ts,
                kind: AgentEventKind::Compaction,
            }),
            _ => {}
        }
    }
    out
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
    sig: GrokSessionSig,
    home: &Path,
    proj_cache: &mut HashMap<String, String>,
) -> Option<ParsedGrokSession> {
    // 任一文件读取出错时整个会话返回 None，由调用方保留上次的完整结果
    let summary = read_text_if_exists(&session_dir.join("summary.json"))?
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or(Value::Null);
    let events_text = read_text_if_exists(&session_dir.join("events.jsonl"))?.unwrap_or_default();
    let usage_text = read_text_if_exists(&session_dir.join("usage.json"))?.unwrap_or_default();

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
    let is_subagent = summary.get("session_kind").and_then(Value::as_str) == Some("subagent");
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
            if let Some(history) = read_text_if_exists(&parent.join("prompt_history.jsonl"))? {
                title = first_prompt_title(&history, &id).unwrap_or_default();
            }
        }
    }

    let mut ev = parse_events(&events_text);
    let start_ts_ms = summary
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_ms)
        .or_else(|| ev.turns.first().map(|t| t.start_ms))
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

        let usage = serde_json::from_str::<Value>(&usage_text).unwrap_or(Value::Null);
        for turn in usage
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
            let primary = turn
                .get("primaryModelId")
                .and_then(Value::as_str)
                .unwrap_or("");
            // 用量在轮次结束时写入，归属到开始时间不晚于结束时间的最近一轮
            let timing = ev
                .turns
                .iter_mut()
                .rev()
                .find(|t| t.start_ms <= ended_ms)
                .filter(|t| !t.matched);
            let timing = timing.map(|t| {
                t.matched = true;
                &*t
            });

            for mu in turn_model_usages(turn) {
                if mu.input_total == 0 && mu.output == 0 {
                    continue;
                }
                let calls = mu.model_calls.max(1);
                let is_primary = mu.model == primary || primary.is_empty();
                let timed = timing.filter(|_| is_primary);
                // 子代理的调用计入父会话用量但不在父会话事件里，调用数对不上时不计速度样本，避免高估
                let calls_match = timed.is_some_and(|t| t.model_calls == calls);
                let e2e_ms = timed
                    .filter(|t| calls_match && t.e2e_ms > 0)
                    .map(|t| t.e2e_ms);
                let decode_ms = timed
                    .filter(|t| calls_match && t.decode_ms > 0)
                    .map(|t| t.decode_ms);
                let ttft_ms = timed
                    .filter(|t| t.ttft_n > 0)
                    .map(|t| t.ttft_sum_ms / t.ttft_n);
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
                    decode_ms,
                    ttft_ms,
                });
            }
            activities.push((ended_ms.div_euclid(1000), project.clone(), id.clone()));
        }
    }

    Some(ParsedGrokSession {
        sig,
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
            events: std::mem::take(&mut ev.events),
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
    for dir in &current_dirs {
        let sig = session_sig(dir);
        if cache.get(dir).is_some_and(|c| c.sig == sig) {
            continue;
        }
        // 瞬态读取失败时保留旧缓存
        if let Some(parsed) = parse_session_dir(dir, sig, home, &mut proj_cache) {
            cache.insert(dir.clone(), parsed);
            changed = true;
        }
    }

    if !changed && !force_reaggregate {
        return None;
    }

    Some(aggregate(cache, pricing, today))
}

fn aggregate(
    cache: &HashMap<PathBuf, ParsedGrokSession>,
    pricing: &PricingTable,
    today: NaiveDate,
) -> ThinkingAgentAggregate {
    thinking_agent::aggregate(&SPEC, cache.values().map(|p| &p.records), pricing, today)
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
    /// 子代理用量已计入父会话。返回父会话目录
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
                json!({"ts": iso(t + 200), "type": "loop_started", "loop_index": 0}),
                json!({"ts": iso(t + 210), "type": "phase_changed", "phase": "waiting_for_model"}),
                json!({"ts": iso(t + 1_210), "type": "first_token"}),
                json!({"ts": iso(t + 1_210), "type": "phase_changed", "phase": "streaming_text"}),
                json!({"ts": iso(t + 3_210), "type": "phase_changed", "phase": "tool_execution"}),
                json!({"ts": iso(t + 3_210), "type": "tool_started", "tool_name": "spawn_subagent"}),
                json!({"ts": iso(t + 5_000), "type": "loop_started", "loop_index": 1}),
                json!({"ts": iso(t + 5_010), "type": "phase_changed", "phase": "waiting_for_model"}),
                json!({"ts": iso(t + 7_010), "type": "first_token"}),
                json!({"ts": iso(t + 8_010), "type": "turn_ended", "outcome": "completed"}),
                json!({"ts": iso(t + 9_000), "type": "turn_started", "turn_number": 1}),
                json!({"ts": iso(t + 9_500), "type": "turn_ended", "outcome": "cancelled"}),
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

    #[test]
    fn verify_grok_parses_turn_usage_and_skips_subagent_usage() {
        let root = std::env::temp_dir().join(format!("tokenbar_grok_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let t = 1_796_614_952_000;
        fixture::write_sessions(&root, "/Users/alice/work/app", t);

        let home = Path::new("/Users/alice");
        let dirs = list_session_dirs(&root).unwrap();
        assert_eq!(dirs.len(), 2);
        let mut proj_cache = HashMap::new();
        let mut cache = HashMap::new();
        for dir in &dirs {
            let parsed = parse_session_dir(dir, session_sig(dir), home, &mut proj_cache).unwrap();
            cache.insert(dir.clone(), parsed);
        }

        let parent = cache
            .values()
            .find(|p| p.records.sessions[0].id == "sess-parent")
            .unwrap();
        let rec = &parent.records;
        assert_eq!(rec.sessions[0].project, "~/work/app");
        assert_eq!(rec.sessions[0].title, "修复登录 页面");
        assert_eq!(rec.prompts.len(), 2);
        assert_eq!(rec.tools.len(), 1);
        assert_eq!(rec.events.len(), 1);
        assert_eq!(rec.requests.len(), 1);
        let a = &rec.requests[0];
        assert_eq!(a.model, "grok-4.7");
        assert_eq!(a.thinking, "high");
        assert_eq!(a.requests, 3);
        assert_eq!(a.inp, 53_091 - 31_872);
        assert_eq!(a.cache_read, 31_872);
        assert_eq!(a.output, 356);
        assert_eq!(a.ts_ms, t + 8_030);
        // 父会话事件里只有两次调用，与含子代理的三次请求对不上，不计速度样本，首字延迟取两次平均
        assert_eq!(a.e2e_ms, None);
        assert_eq!(a.decode_ms, None);
        assert_eq!(a.ttft_ms, Some(1_500));

        let child = cache
            .values()
            .find(|p| p.records.sessions[0].id == "sess-child")
            .unwrap();
        assert!(child.records.requests.is_empty());
        assert!(child.records.prompts.is_empty());
        assert_eq!(child.records.tools.len(), 1);

        let agg = aggregate(
            &cache,
            &PricingTable::default_table(),
            NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
        );
        assert!(agg.unpriced.is_empty());
        assert_eq!(agg.events.len(), 1);
        assert_eq!(agg.events[0].requests, 3);
        assert_eq!(agg.detail.sessions.len(), 1);
        assert_eq!(agg.detail.sessions[0].reqs, 3);
        assert_eq!(agg.detail.sessions[0].tools, 1);
        assert_eq!(agg.detail.tool_calls.len(), 2);
        assert_eq!(agg.detail.usage[0].5, 3);
        // 官方单价 $2 / $0.5 / $6：21219×2 + 31872×0.5 + 356×6 = 60510 微美元
        assert!((agg.events[0].cost - 0.06051).abs() < 1e-9);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_grok_turn_timing_when_calls_match() {
        let text = [
            r#"{"ts":"2026-12-07T03:42:32.719Z","type":"turn_started","turn_number":0}"#,
            r#"{"ts":"2026-12-07T03:42:32.901Z","type":"loop_started","loop_index":0}"#,
            r#"{"ts":"2026-12-07T03:42:32.910Z","type":"phase_changed","phase":"waiting_for_model"}"#,
            r#"{"ts":"2026-12-07T03:42:35.258Z","type":"first_token"}"#,
            r#"{"ts":"2026-12-07T03:42:41.103Z","type":"phase_changed","phase":"tool_execution"}"#,
            r#"{"ts":"2026-12-07T03:42:41.103Z","type":"tool_started","tool_name":"run_terminal_command"}"#,
            r#"{"ts":"2026-12-07T03:42:41.143Z","type":"loop_started","loop_index":1}"#,
            r#"{"ts":"2026-12-07T03:42:41.152Z","type":"phase_changed","phase":"waiting_for_model"}"#,
            r#"{"ts":"2026-12-07T03:42:43.257Z","type":"first_token"}"#,
            r#"{"ts":"2026-12-07T03:42:43.305Z","type":"turn_ended","outcome":"completed"}"#,
        ]
        .join("\n");
        let ev = parse_events(&text);
        assert_eq!(ev.turns.len(), 1);
        let t = &ev.turns[0];
        assert_eq!(t.model_calls, 2);
        assert_eq!(t.ttft_sum_ms, 2_348 + 2_105);
        assert_eq!(t.decode_ms, 5_845 + 48);
        assert_eq!(t.e2e_ms, 8_193 + 2_153);
        assert_eq!(ev.tools.len(), 1);
        assert_eq!(normalize_grok_model("grok-4.7-build-fast"), "grok-4.7-fast");
        assert_eq!(tool_category("run_terminal_command"), "命令行");
    }
}
