use super::common::{
    build_ranked_index, compute_active_minutes, day_offset, fallback_session_title, file_sig,
    find_first_day, list_files, read_text_lines, resolve_project_root, round1, round2, round4,
    top_key_stable, valid_agg_duration_ms, FileSig, LocalClock, OptKey128, StrPool, TextLines,
};
use super::file_cache::FileCache;
use super::log_json::LogJson::{self, Array, Object, Value};
use super::{PlatformSummary, PlatformSummaryBuilder, UnifiedEvent};
use crate::models::{CodexDetail, CodexSessionRow, CodexUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const EFFORT_ORDER: [&str; 7] = ["low", "medium", "high", "xhigh", "ultra", "max", "未记录"];

const SYSTEM_PROMPT_PREFIXES: [&str; 11] = [
    "<environment_context>",
    "<recommended_plugins>",
    "<permissions",
    "<app-context>",
    "# AGENTS.md",
    "<INSTRUCTIONS>",
    "<collaboration_mode>",
    "<turn_aborted>",
    "<subagent_notification>",
    "<external_codex_apps_",
    "# Files mentioned by the user:",
];

const LOG_RECORD: LogJson = Object(&[
    ("timestamp", Value),
    ("type", Value),
    (
        "payload",
        Object(&[
            ("type", Value),
            ("role", Value),
            ("name", Value),
            ("originator", Value),
            ("thread_source", Value),
            (
                "source",
                Object(&[("subagent", Object(&[("other", Value)]))]),
            ),
            ("cwd", Value),
            ("model", Value),
            ("effort", Value),
            (
                "collaboration_mode",
                Object(&[("settings", Object(&[("reasoning_effort", Value)]))]),
            ),
            ("usage", Value),
            ("thread_token_usage", Object(&[("total_tokens", Value)])),
            ("response_id", Value),
            (
                "content",
                Array(&Object(&[("type", Value), ("text", Value)])),
            ),
            ("item", Object(&[("type", Value)])),
            (
                "info",
                Object(&[
                    ("last_token_usage", Value),
                    ("total_token_usage", Object(&[("total_tokens", Value)])),
                ]),
            ),
        ]),
    ),
]);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawCodexTokenEvent {
    pub response_id: OptKey128,
    pub ts_ms: i64,
    pub model: Arc<str>,
    pub effort: Arc<str>,
    pub project: Arc<str>,
    pub cur_total: u64,
    pub raw_in: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
    pub e2e_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawCodexPrompt {
    pub ts_sec: i64,
    pub project: Arc<str>,
    pub entry: Arc<str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawCodexTool {
    pub ts_sec: Option<i64>,
    pub project: Arc<str>,
    pub name: Arc<str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedCodexFile {
    pub sig: FileSig,
    pub sid: String,
    pub is_auto_review: bool,
    pub start_ts: Option<i64>,
    pub project: Arc<str>,
    pub entry: Arc<str>,
    pub title: String,
    pub token_events: Vec<RawCodexTokenEvent>,
    pub prompts: Vec<RawCodexPrompt>,
    pub tools: Vec<RawCodexTool>,
    pub compactions: Vec<i64>,
    pub aborts: Vec<i64>,
    pub activities: Vec<(i64, Arc<str>)>,
}

pub struct CodexAggregateResult {
    pub summary: PlatformSummary,
    pub detail: Arc<CodexDetail>,
    pub unpriced: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CodexDedupKey {
    ResponseId(u128),
    Legacy(String, i64, u64, u64, u64, u64),
}

fn token_dedup_key(sid: &str, ev: &RawCodexTokenEvent) -> CodexDedupKey {
    match ev.response_id.get() {
        Some(rid) => CodexDedupKey::ResponseId(rid),
        None => CodexDedupKey::Legacy(
            sid.to_string(),
            ev.ts_ms,
            ev.cur_total,
            ev.raw_in,
            ev.cache_read,
            ev.output,
        ),
    }
}

fn tool_category(name: &str) -> &'static str {
    if name.starts_with("mcp__") {
        return "MCP 工具";
    }
    match name {
        "exec" | "exec_command" | "shell" | "shell_command" | "write_stdin" => "命令与终端",
        "js" | "js_repl" | "python" => "脚本与沙箱",
        "read_file" | "apply_patch" | "edit_file" | "write_file" | "grep" | "glob" | "list_dir"
        | "view_image" => "文件与搜索",
        "spawn_agent" | "send_message" | "wait_agent" | "close_agent" | "followup_task"
        | "send_input" => "多代理协作",
        "wait" | "sleep" | "request_user_input" | "request_user_input_async" | "update_plan" => {
            "等待与交互"
        }
        "web_search" | "search_web" | "fetch_url" | "open_url" => "联网与浏览",
        _ => "其他",
    }
}

fn entry_label(originator: &str, thread_source: &str) -> String {
    match thread_source {
        "subagent" => return "子代理".into(),
        "realtime_voice" => return "语音".into(),
        _ => {}
    }
    match originator {
        "Codex Desktop" => "桌面版".into(),
        "codex_work_desktop" => "桌面工作版".into(),
        "codex-tui" | "codex_cli_rs" => "终端版".into(),
        "codex_exec" => "命令行 Exec".into(),
        "" => "其他".into(),
        other => other.to_string(),
    }
}

fn extract_human_text(pl: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut parts: Vec<&str> = Vec::new();
    match pl.get("content") {
        Some(serde_json::Value::String(s)) => parts.push(s.as_str()),
        Some(serde_json::Value::Array(arr)) => {
            for item in arr {
                let typ = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if typ == "input_text" || typ == "text" {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        if !t.is_empty() {
                            parts.push(t);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    let joined = parts.join("\n");
    let trimmed = joined.trim();
    if trimmed.is_empty()
        || SYSTEM_PROMPT_PREFIXES
            .iter()
            .any(|pre| trimmed.starts_with(pre))
    {
        return String::new();
    }
    let collapsed: String = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(120).collect()
}

fn parse_ts_ms(ts_str: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(ts_str)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn sid_from_path(path: &Path) -> String {
    path.file_name()
        .map(|s| {
            s.to_string_lossy()
                .trim_end_matches(".zst")
                .trim_end_matches(".jsonl")
                .to_string()
        })
        .unwrap_or_default()
}

/// 解析单个会话日志；读取或解压中途出错时返回 `None`
fn parse_codex_lines(
    mut lines: TextLines<impl BufRead>,
    sid: String,
    sig: FileSig,
    home: &Path,
) -> Option<ParsedCodexFile> {
    let mut pool = StrPool::default();
    let mut cur_model = pool.intern("unknown");
    let mut first_known_model: Option<Arc<str>> = None;
    let mut cur_effort = pool.intern("未记录");
    let mut cur_project = pool.intern("未记录项目");
    let mut sess_project = Arc::clone(&cur_project);
    let mut proj_cache: HashMap<String, String> = HashMap::new();
    let mut originator = String::new();
    let mut thread_source = "user".to_string();
    let mut entry = pool.intern("其他");
    let mut title = String::new();
    let mut start_ts: Option<i64> = None;
    let mut prev_total: u64 = 0;

    // 优先使用带唯一 response_id 的 token_usage_record，旧日志无此事件时回退到 event_msg.token_count
    let mut tur_events = Vec::new();
    let mut tc_events = Vec::new();
    // 分别追踪新版（token_usage_record 在工具输出前）与旧版（token_count 在工具输出后）的请求起止时刻，剥离本地工具执行耗时
    let mut tur_start_ms: Option<i64> = None;
    let mut tur_last_model_ms: Option<i64> = None;
    let mut tc_start_ms: Option<i64> = None;
    let mut tc_last_model_ms: Option<i64> = None;
    // 回退路径仅在当前轮次实际出现模型输出后才将 token_count 记为有效调用，避免把额度报错或中止时回显的历史快照误算为新请求
    let mut tc_saw_model_output = false;
    let mut prompts = Vec::new();
    let mut tools = Vec::new();
    let mut compactions = Vec::new();
    let mut aborts = Vec::new();
    let mut activities = Vec::new();

    while let Some(line) = lines.next_line().ok()? {
        if line.is_empty() {
            continue;
        }
        let Ok(d) = LOG_RECORD.parse(&line) else {
            continue;
        };
        let ts_ms = d
            .get("timestamp")
            .and_then(|v| v.as_str())
            .and_then(parse_ts_ms);
        let ts_sec = ts_ms.map(|ms| ms.div_euclid(1000));
        let top_type = d.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let Some(pl) = d.get("payload").and_then(|v| v.as_object()) else {
            if top_type == "compacted" {
                if let Some(s) = ts_sec {
                    compactions.push(s);
                }
            }
            continue;
        };

        if let Some(s) = ts_sec {
            if start_ts.is_none_or(|cur| s < cur) {
                start_ts = Some(s);
            }
        }

        match top_type {
            "session_meta" => {
                if let Some(orig) = pl.get("originator").and_then(|v| v.as_str()) {
                    if !orig.is_empty() {
                        originator = orig.to_string();
                    }
                }
                if let Some(tsrc) = pl.get("thread_source").and_then(|v| v.as_str()) {
                    if !tsrc.is_empty() {
                        thread_source = tsrc.to_string();
                    }
                } else if pl
                    .get("source")
                    .and_then(|s| s.get("subagent"))
                    .and_then(|s| s.get("other"))
                    .and_then(|v| v.as_str())
                    == Some("guardian")
                {
                    thread_source = "guardian_review".into();
                }
                if let Some(cwd) = pl.get("cwd").and_then(|v| v.as_str()) {
                    if !cwd.is_empty() {
                        let resolved = resolve_project_root(cwd, home, &mut proj_cache);
                        cur_project = pool.intern(&resolved);
                        sess_project = Arc::clone(&cur_project);
                    }
                }
                entry = pool.intern(&entry_label(&originator, &thread_source));
            }
            "turn_context" => {
                if let Some(m) = pl.get("model").and_then(|v| v.as_str()) {
                    if !m.is_empty() {
                        cur_model = pool.intern(m);
                        if first_known_model.is_none() {
                            first_known_model = Some(Arc::clone(&cur_model));
                        }
                    }
                }
                let eff_opt = pl.get("effort").and_then(|v| v.as_str()).or_else(|| {
                    pl.get("collaboration_mode")
                        .and_then(|c| c.get("settings"))
                        .and_then(|s| s.get("reasoning_effort"))
                        .and_then(|v| v.as_str())
                });
                if let Some(eff) = eff_opt {
                    let lower = eff.to_lowercase();
                    cur_effort = if EFFORT_ORDER.contains(&lower.as_str()) {
                        pool.intern(&lower)
                    } else {
                        pool.intern("未记录")
                    };
                }
                if let Some(cwd) = pl.get("cwd").and_then(|v| v.as_str()) {
                    if !cwd.is_empty() {
                        let resolved = resolve_project_root(cwd, home, &mut proj_cache);
                        cur_project = pool.intern(&resolved);
                        if &*sess_project == "未记录项目" {
                            sess_project = Arc::clone(&cur_project);
                        }
                    }
                }
            }
            "token_usage_record" => {
                let Some(ms) = ts_ms else { continue };
                let Some(u) = pl.get("usage").and_then(|v| v.as_object()) else {
                    continue;
                };
                let raw_in = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let cache_read = u
                    .get("cached_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let cache_write = u
                    .get("cache_write_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let output = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let reasoning = u
                    .get("reasoning_output_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                if raw_in == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
                    continue;
                }
                let cur_total = pl
                    .get("thread_token_usage")
                    .and_then(|v| v.get("total_tokens"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let response_id = pl
                    .get("response_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map_or(OptKey128::NONE, OptKey128::hash_str);
                let rec_model = pl
                    .get("model")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| pool.intern(s))
                    .unwrap_or_else(|| Arc::clone(&cur_model));
                let e2e_ms = tur_start_ms.and_then(|st| {
                    let end = tur_last_model_ms
                        .filter(|&e| e > st && e <= ms)
                        .unwrap_or(ms);
                    (end > st).then_some((end - st) as u64)
                });
                tur_last_model_ms = None;
                tur_start_ms = Some(ms);
                tur_events.push(RawCodexTokenEvent {
                    response_id,
                    ts_ms: ms,
                    model: rec_model,
                    effort: Arc::clone(&cur_effort),
                    project: Arc::clone(&cur_project),
                    cur_total,
                    raw_in,
                    cache_read,
                    cache_write,
                    output,
                    reasoning,
                    e2e_ms,
                });
            }
            "compacted" => {
                if let Some(s) = ts_sec {
                    compactions.push(s);
                }
            }
            "response_item" => {
                let pt = pl.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if pt == "custom_tool_call" || pt == "function_call" {
                    tc_saw_model_output = true;
                    if let Some(ms) = ts_ms {
                        tur_last_model_ms = Some(ms);
                        tc_last_model_ms = Some(ms);
                    }
                    let tname =
                        pool.intern(pl.get("name").and_then(|v| v.as_str()).unwrap_or("unknown"));
                    tools.push(RawCodexTool {
                        ts_sec,
                        project: Arc::clone(&cur_project),
                        name: tname,
                    });
                    if let Some(s) = ts_sec {
                        activities.push((s, Arc::clone(&cur_project)));
                    }
                } else if pt == "custom_tool_call_output" || pt == "function_call_output" {
                    if let Some(ms) = ts_ms {
                        tur_start_ms = Some(ms);
                        tur_last_model_ms = None;
                    }
                } else if pt == "reasoning" {
                    tc_saw_model_output = true;
                    if let Some(ms) = ts_ms {
                        tur_last_model_ms = Some(ms);
                        tc_last_model_ms = Some(ms);
                    }
                } else if pt == "message" && pl.get("role").and_then(|v| v.as_str()) == Some("user")
                {
                    tc_saw_model_output = false;
                    if let Some(ms) = ts_ms {
                        tur_start_ms = Some(ms);
                        tur_last_model_ms = None;
                        tc_start_ms = Some(ms);
                        tc_last_model_ms = None;
                    }
                    if title.is_empty() {
                        let txt = extract_human_text(pl);
                        if !txt.is_empty() {
                            title = txt;
                        }
                    }
                    if let Some(s) = ts_sec {
                        activities.push((s, Arc::clone(&cur_project)));
                    }
                } else if pt == "message" || pt == "agent_message" {
                    if pt == "agent_message"
                        || pl.get("role").and_then(|v| v.as_str()) == Some("assistant")
                    {
                        tc_saw_model_output = true;
                        if let Some(ms) = ts_ms {
                            tur_last_model_ms = Some(ms);
                            tc_last_model_ms = Some(ms);
                        }
                    }
                    if let Some(s) = ts_sec {
                        activities.push((s, Arc::clone(&cur_project)));
                    }
                }
            }
            "event_msg" => {
                let pt = pl.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if pt == "task_started" {
                    tc_saw_model_output = false;
                    if let Some(ms) = ts_ms {
                        tur_start_ms = Some(ms);
                        tur_last_model_ms = None;
                        tc_start_ms = Some(ms);
                        tc_last_model_ms = None;
                    }
                    if let Some(s) = ts_sec {
                        entry = pool.intern(&entry_label(&originator, &thread_source));
                        prompts.push(RawCodexPrompt {
                            ts_sec: s,
                            project: Arc::clone(&cur_project),
                            entry: Arc::clone(&entry),
                        });
                        activities.push((s, Arc::clone(&cur_project)));
                    }
                } else if pt == "item_completed" {
                    if pl
                        .get("item")
                        .and_then(|i| i.get("type"))
                        .and_then(|v| v.as_str())
                        == Some("UserMessage")
                    {
                        tc_saw_model_output = false;
                        if let Some(ms) = ts_ms {
                            tur_start_ms = Some(ms);
                            tur_last_model_ms = None;
                            tc_start_ms = Some(ms);
                            tc_last_model_ms = None;
                        }
                    }
                } else if pt == "turn_aborted" {
                    if let Some(s) = ts_sec {
                        aborts.push(s);
                    }
                } else if pt == "token_count" {
                    let Some(ms) = ts_ms else { continue };
                    let Some(info) = pl.get("info").and_then(|v| v.as_object()) else {
                        continue;
                    };
                    let Some(u) = info.get("last_token_usage").and_then(|v| v.as_object()) else {
                        continue;
                    };
                    let cur_total = info
                        .get("total_token_usage")
                        .and_then(|v| v.get("total_tokens"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let delta = cur_total as i128 - prev_total as i128;
                    prev_total = cur_total;
                    if delta == 0 || !tc_saw_model_output {
                        continue;
                    }
                    let raw_in = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    let cache_read = u
                        .get("cached_input_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let cache_write = u
                        .get("cache_write_input_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let output = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    let reasoning = u
                        .get("reasoning_output_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    if raw_in == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
                        continue;
                    }
                    let e2e_ms = tc_start_ms.and_then(|st| {
                        let end = tc_last_model_ms
                            .filter(|&e| e > st && e <= ms)
                            .unwrap_or(ms);
                        (end > st).then_some((end - st) as u64)
                    });
                    tc_start_ms = Some(ms);
                    tc_last_model_ms = None;
                    tc_saw_model_output = false;
                    tc_events.push(RawCodexTokenEvent {
                        response_id: OptKey128::NONE,
                        ts_ms: ms,
                        model: Arc::clone(&cur_model),
                        effort: Arc::clone(&cur_effort),
                        project: Arc::clone(&cur_project),
                        cur_total,
                        raw_in,
                        cache_read,
                        cache_write,
                        output,
                        reasoning,
                        e2e_ms,
                    });
                }
            }
            _ => {}
        }
    }

    let mut token_events = if !tur_events.is_empty() {
        tur_events
    } else {
        tc_events
    };
    for ev in &mut token_events {
        if &*ev.model == "unknown" {
            if let Some(ref fm) = first_known_model {
                ev.model = Arc::clone(fm);
            }
        }
        if &*ev.project == "未记录项目" && &*sess_project != "未记录项目" {
            ev.project = Arc::clone(&sess_project);
        }
    }

    token_events.shrink_to_fit();
    prompts.shrink_to_fit();
    tools.shrink_to_fit();
    compactions.shrink_to_fit();
    aborts.shrink_to_fit();
    activities.shrink_to_fit();

    Some(ParsedCodexFile {
        sig,
        sid,
        is_auto_review: thread_source == "guardian_review",
        start_ts,
        project: sess_project,
        entry,
        title,
        token_events,
        prompts,
        tools,
        compactions,
        aborts,
        activities,
    })
}

fn parse_single_file(path: &Path, sig: FileSig, home: &Path) -> Option<ParsedCodexFile> {
    parse_codex_lines(read_text_lines(path)?, sid_from_path(path), sig, home)
}

/// 扫描 sessions 与 archived_sessions 并按会话 ID 去重，防止归档过渡期双份文件重复统计。
/// 任一目录列举出错时返回 `None`
fn list_session_files(codex_root: &Path) -> Option<Vec<PathBuf>> {
    let mut by_sid: BTreeMap<String, (usize, u64, PathBuf)> = BTreeMap::new();
    for (prio, sub) in ["sessions", "archived_sessions"].iter().enumerate() {
        let sub_files = list_files(&codex_root.join(sub), usize::MAX, |p| {
            let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            n.ends_with(".jsonl") || n.ends_with(".jsonl.zst")
        })?;
        for p in sub_files {
            let sid = sid_from_path(&p);
            let size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            by_sid
                .entry(sid)
                .and_modify(|cur| {
                    if prio < cur.0 || (prio == cur.0 && size > cur.1) {
                        *cur = (prio, size, p.clone());
                    }
                })
                .or_insert((prio, size, p));
        }
    }
    Some(by_sid.into_values().map(|(_, _, p)| p).collect())
}

pub(super) fn sync_and_aggregate(
    cache: &mut FileCache<FileSig, ParsedCodexFile>,
    home: &Path,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<CodexAggregateResult> {
    let mut candidates: Vec<PathBuf> = if home.as_os_str().is_empty() {
        Vec::new()
    } else {
        // 目录列举出错时沿用已缓存的文件，避免瞬态失败清空数据
        list_session_files(&home.join(".codex")).unwrap_or_else(|| cache.keys().cloned().collect())
    };
    candidates.sort();

    let live_set: HashSet<&Path> = candidates.iter().map(PathBuf::as_path).collect();
    let removed_any = cache.retain(|path| live_set.contains(path));

    let mut to_parse: Vec<(PathBuf, FileSig)> = Vec::new();
    for p in &candidates {
        let Some(sig) = file_sig(p) else { continue };
        if cache.current_metadata(p) != Some(&sig) {
            to_parse.push((p.clone(), sig));
        }
    }

    if !force_reaggregate && !removed_any && to_parse.is_empty() {
        return None;
    }

    if !to_parse.is_empty() {
        let parsed: Vec<(PathBuf, Option<ParsedCodexFile>)> = to_parse
            .into_par_iter()
            .map(|(p, sig)| {
                let res = parse_single_file(&p, sig, home);
                (p, res)
            })
            .collect();
        for (p, item) in parsed {
            if let Some(f) = item {
                cache.insert(p, f.sig.clone(), f);
            }
        }
    }

    let mut seen_token_keys: FxHashSet<CodexDedupKey> = FxHashSet::default();
    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut summary_builder = PlatformSummaryBuilder::new("codex", today);

    #[derive(Default)]
    struct CodexUsageBucket {
        n: u64,
        inp: u64,
        cr: u64,
        cw: u64,
        out: u64,
        reason: u64,
        cost: f64,
        ci: f64,
        ccr: f64,
        ccw: f64,
        co: f64,
        cache_saved: f64,
        tps_out: u64,
        tps_ms: u64,
    }
    let mut usage_map: HashMap<(NaiveDate, u32, String, String, String), CodexUsageBucket> =
        HashMap::new();
    let mut prompts_map: HashMap<(NaiveDate, u32, String, String), u64> = HashMap::new();
    let mut tools_map: HashMap<(NaiveDate, String, String), u64> = HashMap::new();
    // 按日运行事件：(自动审查, 上下文压缩, 回合中止, 长上下文)
    let mut events_map: BTreeMap<NaiveDate, (u64, u64, u64, u64)> = BTreeMap::new();
    let mut session_days: HashSet<(NaiveDate, String)> = HashSet::new();
    let mut activity: Vec<(i64, Arc<str>, Arc<str>)> = Vec::new();
    let mut clock = LocalClock::default();

    struct SessAcc {
        id: String,
        start_ts: Option<i64>,
        project: String,
        entry: String,
        title: String,
        prompts: u64,
        requests: u64,
        tools: u64,
        inp: u64,
        cr: u64,
        cw: u64,
        out: u64,
        cost: f64,
        models: HashMap<String, u64>,
    }
    let mut sessions: HashMap<String, SessAcc> = HashMap::new();

    for p in &candidates {
        let Some(file) = cache.get(p).ok()? else {
            continue;
        };
        let sid = file.sid.clone();
        // 自动安全审查（guardian_review）为 OpenAI 免费后台子线程，仅统计触发次数，不计入用量、会话与流水
        if file.is_auto_review {
            for ev in &file.token_events {
                if !seen_token_keys.insert(token_dedup_key(&sid, ev)) {
                    continue;
                }
                if let Some(dt) = clock.local(ev.ts_ms) {
                    events_map.entry(dt.date()).or_insert((0, 0, 0, 0)).0 += 1;
                }
            }
            continue;
        }
        let sess = sessions.entry(sid.clone()).or_insert_with(|| SessAcc {
            id: sid.clone(),
            start_ts: file.start_ts,
            project: file.project.to_string(),
            entry: file.entry.to_string(),
            title: file.title.clone(),
            prompts: 0,
            requests: 0,
            tools: 0,
            inp: 0,
            cr: 0,
            cw: 0,
            out: 0,
            cost: 0.0,
            models: HashMap::new(),
        });
        if let Some(st) = file.start_ts {
            if sess.start_ts.is_none_or(|cur| st < cur) {
                sess.start_ts = Some(st);
            }
        }
        if sess.project == "未记录项目" && &*file.project != "未记录项目" {
            sess.project = file.project.to_string();
        }
        if sess.title.is_empty() && !file.title.is_empty() {
            sess.title = file.title.clone();
        }

        let session: Arc<str> = sid.as_str().into();
        let title: Arc<str> = fallback_session_title(&sess.title, &sid).into();
        for &(s, ref proj) in &file.activities {
            activity.push((s, Arc::clone(proj), Arc::clone(&session)));
        }
        for &s in &file.compactions {
            if let Some(dt) = clock.local(s * 1000) {
                events_map.entry(dt.date()).or_insert((0, 0, 0, 0)).1 += 1;
            }
        }
        for &s in &file.aborts {
            if let Some(dt) = clock.local(s * 1000) {
                events_map.entry(dt.date()).or_insert((0, 0, 0, 0)).2 += 1;
            }
        }
        for t in &file.tools {
            sess.tools += 1;
            if let Some(s) = t.ts_sec {
                if let Some(dt) = clock.local(s * 1000) {
                    let day = dt.date();
                    *tools_map
                        .entry((day, t.project.to_string(), t.name.to_string()))
                        .or_insert(0) += 1;
                }
            }
        }
        for pr in &file.prompts {
            if let Some(dt) = clock.local(pr.ts_sec * 1000) {
                let day = dt.date();
                session_days.insert((day, sid.clone()));
                *prompts_map
                    .entry((day, dt.hour(), pr.project.to_string(), pr.entry.to_string()))
                    .or_insert(0) += 1;
                sess.prompts += 1;
            }
        }

        for ev in &file.token_events {
            if !seen_token_keys.insert(token_dedup_key(&sid, ev)) {
                continue;
            }
            let Some(dt) = clock.local(ev.ts_ms) else {
                continue;
            };
            let day = dt.date();
            if &*ev.model == "codex-auto-review" {
                events_map.entry(day).or_insert((0, 0, 0, 0)).0 += 1;
                continue;
            }
            activity.push((
                ev.ts_ms.div_euclid(1000),
                Arc::clone(&ev.project),
                Arc::clone(&session),
            ));
            session_days.insert((day, sid.clone()));

            // 未定价模型保留 Token 与请求统计，仅将费用计为 $0
            let cb = match pricing.openai_cost(
                &ev.model,
                ev.raw_in,
                ev.cache_read,
                ev.cache_write,
                ev.output,
            ) {
                Some(b) => b,
                None => {
                    *unpriced.entry(ev.model.to_string()).or_insert(0) += 1;
                    CostBreakdown::default()
                }
            };

            let inp = ev
                .raw_in
                .saturating_sub(ev.cache_read.saturating_add(ev.cache_write));
            let cost = cb.total();

            if cb.long_ctx {
                events_map.entry(day).or_insert((0, 0, 0, 0)).3 += 1;
            }

            let b = usage_map
                .entry((
                    day,
                    dt.hour(),
                    ev.project.to_string(),
                    ev.model.to_string(),
                    ev.effort.to_string(),
                ))
                .or_default();
            b.n += 1;
            b.inp += inp;
            b.cr += ev.cache_read;
            b.cw += ev.cache_write;
            b.out += ev.output;
            b.reason += ev.reasoning;
            b.cost += cost;
            b.ci += cb.c_in;
            b.ccr += cb.c_cr;
            b.ccw += cb.c_cw;
            b.co += cb.c_out;
            b.cache_saved += cb.cache_saved;
            if let Some(ms) = valid_agg_duration_ms(ev.output, ev.e2e_ms) {
                b.tps_out += ev.output;
                b.tps_ms += ms;
            }

            sess.requests += 1;
            sess.inp += inp;
            sess.cr += ev.cache_read;
            sess.cw += ev.cache_write;
            sess.out += ev.output;
            sess.cost += cost;
            *sess.models.entry(ev.model.to_string()).or_insert(0) += 1;

            summary_builder.push(UnifiedEvent {
                platform: "codex",
                requests: 1,
                session: Arc::clone(&session),
                project: Arc::clone(&ev.project),
                session_title: Arc::clone(&title),
                ts_ms: ev.ts_ms,
                date: day,
                model: Arc::clone(&ev.model),
                effort: Arc::clone(&ev.effort),
                input: inp,
                cache_read: ev.cache_read,
                cache_write: ev.cache_write,
                output: ev.output,
                cost,
                ci: cb.c_in,
                ccr: cb.c_cr,
                ccw: cb.c_cw,
                co: cb.c_out,
                e2e_ms: ev.e2e_ms,
                decode_ms: None,
                ttft_ms: None,
            });
        }
    }

    let active_stats = compute_active_minutes(&mut activity);
    drop(activity);
    let mut valid_sessions: Vec<SessAcc> = sessions
        .into_values()
        .filter(|s| s.start_ts.is_some() && (s.requests > 0 || s.prompts > 0))
        .collect();
    valid_sessions.sort_by(|a, b| {
        a.start_ts
            .unwrap_or(0)
            .cmp(&b.start_ts.unwrap_or(0))
            .then_with(|| a.id.cmp(&b.id))
    });

    let first_day = find_first_day(
        today,
        usage_map
            .keys()
            .map(|k| k.0)
            .chain(prompts_map.keys().map(|k| k.0))
            .chain(tools_map.keys().map(|k| k.0))
            .chain(events_map.keys().copied()),
    );

    let mut proj_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, proj, _, _), b) in &usage_map {
        *proj_score.entry(proj.clone()).or_insert(0) += b.inp + b.cr + b.cw + b.out;
    }
    for s in &valid_sessions {
        proj_score.entry(s.project.clone()).or_insert(0);
    }
    for (_, _, proj, _) in prompts_map.keys() {
        proj_score.entry(proj.clone()).or_insert(0);
    }
    for (_, _, proj) in active_stats.by_slot.keys() {
        proj_score.entry(proj.to_string()).or_insert(0);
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

    let mut tool_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, t), cnt) in &tools_map {
        *tool_score.entry(t.clone()).or_insert(0) += *cnt;
    }
    let (tools, tool_i) = build_ranked_index(tool_score);

    let mut entry_score: HashMap<String, u64> = HashMap::new();
    for s in &valid_sessions {
        *entry_score.entry(s.entry.clone()).or_insert(0) += 1;
    }
    for (_, _, _, ent) in prompts_map.keys() {
        entry_score.entry(ent.clone()).or_insert(0);
    }
    let (entries, entry_i) = build_ranked_index(entry_score);

    let sess_i: HashMap<String, usize> = valid_sessions
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();

    let eff_idx = |e: &str| -> usize {
        EFFORT_ORDER
            .iter()
            .position(|&x| x == e)
            .unwrap_or(EFFORT_ORDER.len() - 1)
    };

    let usage_rows = usage_map
        .into_iter()
        .map(|((d, hr, proj, m, eff), b)| {
            CodexUsageRow(
                day_offset(first_day, d),
                hr,
                proj_i[&proj],
                model_i[&m],
                eff_idx(&eff),
                b.n,
                b.inp,
                b.cr,
                b.cw,
                b.out,
                b.reason,
                round4(b.cost),
                round4(b.ci),
                round4(b.ccr),
                round4(b.ccw),
                round4(b.co),
                round4(b.cache_saved),
                b.tps_out,
                b.tps_ms,
            )
        })
        .collect();

    let prompt_rows = prompts_map
        .into_iter()
        .filter_map(|((d, hr, proj, ent), cnt)| {
            Some((
                day_offset(first_day, d),
                hr,
                *proj_i.get(&proj)?,
                *entry_i.get(&ent)?,
                cnt,
            ))
        })
        .collect();

    let active_rows = active_stats
        .by_slot
        .into_iter()
        .filter_map(|((d, hr, proj), mins)| {
            Some((
                day_offset(first_day, d),
                hr,
                *proj_i.get(proj.as_ref())?,
                round2(mins),
            ))
        })
        .collect();

    let tool_rows = tools_map
        .into_iter()
        .filter_map(|((d, proj, t), cnt)| {
            Some((
                day_offset(first_day, d),
                *proj_i.get(&proj)?,
                *tool_i.get(&t)?,
                cnt,
            ))
        })
        .collect();

    let event_rows = events_map
        .into_iter()
        .map(|(d, (ar, cmp, ab, lc))| (day_offset(first_day, d), ar, cmp, ab, lc))
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, sid)| Some((day_offset(first_day, d), *sess_i.get(&sid)?)))
        .collect();

    let session_rows = valid_sessions
        .into_iter()
        .map(|s| {
            let dt = Local
                .timestamp_opt(s.start_ts.unwrap_or(0), 0)
                .single()
                .unwrap_or_else(Local::now);
            let top_model = top_key_stable(&s.models)
                .and_then(|m| model_i.get(m).copied())
                .map(|i| i as i64)
                .unwrap_or(-1);
            let title = fallback_session_title(&s.title, &s.id);
            CodexSessionRow {
                proj_idx: proj_i[&s.project],
                day_idx: day_offset(first_day, dt.date_naive()),
                hour: dt.hour(),
                minute: dt.minute(),
                entry_idx: entry_i[&s.entry],
                prompts: s.prompts,
                active_min: round1(*active_stats.by_session.get(s.id.as_str()).unwrap_or(&0.0)),
                reqs: s.requests,
                tools: s.tools,
                r#in: s.inp,
                cr: s.cr,
                cw: s.cw,
                out: s.out,
                cost: round4(s.cost),
                top_model_idx: top_model,
                id: s.id,
                title,
            }
        })
        .collect();

    let detail = CodexDetail {
        first_day: first_day.format("%Y-%m-%d").to_string(),
        day_count: (today - first_day).num_days() + 1,
        projects,
        models,
        efforts: EFFORT_ORDER.iter().map(|s| s.to_string()).collect(),
        tools: tools
            .into_iter()
            .map(|t| {
                let cat = tool_category(&t).to_string();
                (t, cat)
            })
            .collect(),
        entries,
        usage: usage_rows,
        prompts: prompt_rows,
        active: active_rows,
        tool_calls: tool_rows,
        events: event_rows,
        session_days: session_day_rows,
        sessions: session_rows,
    };

    cache.spill_cold(|sig| Some(sig.mtime_ms));
    Some(CodexAggregateResult {
        summary: summary_builder.finish(),
        detail: Arc::new(detail),
        unpriced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_codex_text(text: &str, sid: String, sig: FileSig, home: &Path) -> ParsedCodexFile {
        parse_codex_lines(TextLines::new(text.as_bytes()), sid, sig, home).unwrap()
    }

    #[test]
    fn verify_codex_project_backfill_without_model() {
        let log = concat!(
            r#"{"timestamp":"2026-12-03T10:00:00Z","type":"token_usage_record","payload":{"usage":{"input_tokens":100,"output_tokens":50}}}"#,
            "\n",
            r#"{"timestamp":"2026-12-03T10:00:01Z","type":"session_meta","payload":{"cwd":"/Users/alice/work/app"}}"#,
            "\n"
        );
        let parsed = parse_codex_text(
            log,
            "sid-test".into(),
            FileSig {
                mtime_ms: 1,
                size: 10,
            },
            Path::new("/Users/alice"),
        );
        assert_eq!(parsed.token_events.len(), 1);
        assert_eq!(&*parsed.token_events[0].model, "unknown");
        assert_eq!(&*parsed.token_events[0].project, "~/work/app");
    }

    #[test]
    fn verify_codex_token_count_fallback_ignores_stale_snapshots() {
        let sig = FileSig {
            mtime_ms: 1,
            size: 10,
        };
        let home = Path::new("/Users/alice");

        // 1. 分页续传文件在额度超限时无模型输出，仅回显父会话历史 token_count，不应入账
        let failed_turn = concat!(
            r#"{"timestamp":"2026-12-05T19:24:44.042Z","type":"session_meta","payload":{"cwd":"/Users/alice/work/app","history_mode":"paginated"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-05T19:24:47.639Z","type":"turn_context","payload":{"model":"gpt-6.2-sol"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-05T19:24:47.643Z","type":"response_item","payload":{"type":"message","role":"user","content":[]}}"#,
            "\n",
            r#"{"timestamp":"2026-12-05T19:24:48.953Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":7289801},"last_token_usage":{"input_tokens":181470,"cached_input_tokens":181248,"output_tokens":1038,"reasoning_output_tokens":29}}}}"#,
            "\n"
        );
        let parsed_failed = parse_codex_text(failed_turn, "sid-failed".into(), sig.clone(), home);
        assert!(parsed_failed.token_events.is_empty());

        // 2. 启动时回显的历史 token_count 应仅更新基线 prev_total，后续同累计值中止也不重复入账
        let aborted_turn = concat!(
            r#"{"timestamp":"2026-11-18T06:25:46.952Z","type":"turn_context","payload":{"model":"codex-auto-review"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-18T06:25:46.953Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":360937},"last_token_usage":{"input_tokens":56093,"output_tokens":123}}}}"#,
            "\n",
            r#"{"timestamp":"2026-11-18T06:25:46.979Z","type":"event_msg","payload":{"type":"task_started"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-18T06:25:49.000Z","type":"response_item","payload":{"type":"reasoning"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-18T06:25:50.770Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":360937},"last_token_usage":{"input_tokens":56093,"output_tokens":123}}}}"#,
            "\n"
        );
        let parsed_aborted =
            parse_codex_text(aborted_turn, "sid-aborted".into(), sig.clone(), home);
        assert!(parsed_aborted.token_events.is_empty());

        // 3. 旧版日志中确有模型输出时的 token_count 仍正常记录并计算端到端耗时
        let legacy_valid = concat!(
            r#"{"timestamp":"2026-07-10T10:00:00.000Z","type":"turn_context","payload":{"model":"gpt-5.6-sol"}}"#,
            "\n",
            r#"{"timestamp":"2026-07-10T10:00:01.000Z","type":"event_msg","payload":{"type":"task_started"}}"#,
            "\n",
            r#"{"timestamp":"2026-07-10T10:00:04.500Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[]}}"#,
            "\n",
            r#"{"timestamp":"2026-07-10T10:00:04.600Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":500},"last_token_usage":{"input_tokens":300,"output_tokens":200}}}}"#,
            "\n"
        );
        let parsed_legacy = parse_codex_text(legacy_valid, "sid-legacy".into(), sig, home);
        assert_eq!(parsed_legacy.token_events.len(), 1);
        assert_eq!(parsed_legacy.token_events[0].output, 200);
        assert_eq!(parsed_legacy.token_events[0].e2e_ms, Some(3500));
    }
}
