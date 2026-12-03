use crate::models::{CodexDetail, CodexSessionRow, CodexUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSig {
    pub mtime_ms: u128,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct RawCodexTokenEvent {
    pub response_id: Option<String>,
    pub ts_ms: i64,
    pub model: String,
    pub effort: String,
    pub project: String,
    pub cur_total: u64,
    pub raw_in: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}

#[derive(Debug, Clone)]
pub struct RawCodexPrompt {
    pub ts_sec: i64,
    pub project: String,
    pub entry: String,
    pub count_prompt: bool,
}

#[derive(Debug, Clone)]
pub struct RawCodexTool {
    pub ts_sec: Option<i64>,
    pub project: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct ParsedCodexFile {
    pub sig: FileSig,
    pub is_zst: bool,
    pub sid: String,
    pub start_ts: Option<i64>,
    pub project: String,
    pub entry: String,
    pub title: String,
    pub token_events: Vec<RawCodexTokenEvent>,
    pub prompts: Vec<RawCodexPrompt>,
    pub tools: Vec<RawCodexTool>,
    pub compactions: Vec<i64>,
    pub aborts: Vec<i64>,
    pub activities: Vec<(i64, String)>,
}

#[derive(Debug, Clone)]
pub struct UnifiedCodexEvent {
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
}

pub struct CodexAggregateResult {
    pub events: Vec<UnifiedCodexEvent>,
    pub detail: CodexDetail,
    pub auto_review_count: u64,
    pub zst_count: u64,
    pub unpriced: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CodexDedupKey {
    ResponseId(String),
    Legacy(String, i64, u64, u64, u64, u64),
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
        "guardian_review" => return "自动审查".into(),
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

fn project_of(cwd: &str, home: &Path, home_str: &str) -> String {
    if cwd.is_empty() {
        return "未记录项目".into();
    }
    let path = Path::new(cwd);
    for candidate in path.ancestors() {
        if candidate == home || !candidate.starts_with(home) {
            break;
        }
        if candidate.join(".git").exists() {
            let s = candidate.to_string_lossy();
            return if let Some(stripped) = s.strip_prefix(home_str) {
                format!("~{}", stripped)
            } else {
                s.into_owned()
            };
        }
    }
    if !home_str.is_empty() && cwd.starts_with(home_str) {
        format!("~{}", &cwd[home_str.len()..])
    } else {
        cwd.to_string()
    }
}

fn extract_human_text(pl: &serde_json::Value) -> String {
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

fn read_codex_text(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    let raw = fs::read(path).ok()?;
    if name.ends_with(".jsonl.zst") {
        let decoded = zstd::stream::decode_all(Cursor::new(raw)).ok()?;
        Some(String::from_utf8_lossy(&decoded).into_owned())
    } else {
        Some(String::from_utf8_lossy(&raw).into_owned())
    }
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

fn parse_single_file(
    path: &Path,
    sig: FileSig,
    home: &Path,
    home_str: &str,
) -> Option<ParsedCodexFile> {
    let text = read_codex_text(path)?;
    let fname = path.file_name()?.to_string_lossy();
    let is_zst = fname.ends_with(".jsonl.zst");
    let sid = sid_from_path(path);

    let mut cur_model = "unknown".to_string();
    let mut first_known_model: Option<String> = None;
    let mut cur_effort = "未记录".to_string();
    let mut cur_project = "未记录项目".to_string();
    let mut sess_project = "未记录项目".to_string();
    let mut originator = String::new();
    let mut thread_source = "user".to_string();
    let mut entry = "其他".to_string();
    let mut title = String::new();
    let mut start_ts: Option<i64> = None;
    let mut prev_total: u64 = 0;

    // 优先使用带唯一 response_id 的 token_usage_record，旧日志无此事件时回退到 event_msg.token_count
    let mut tur_events = Vec::new();
    let mut tc_events = Vec::new();
    let mut prompts = Vec::new();
    let mut tools = Vec::new();
    let mut compactions = Vec::new();
    let mut aborts = Vec::new();
    let mut activities = Vec::new();

    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let Ok(d) = serde_json::from_str::<serde_json::Value>(line) else {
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
                }
                if let Some(cwd) = pl.get("cwd").and_then(|v| v.as_str()) {
                    if !cwd.is_empty() {
                        cur_project = project_of(cwd, home, home_str);
                        sess_project = cur_project.clone();
                    }
                }
                entry = entry_label(&originator, &thread_source);
            }
            "turn_context" => {
                if let Some(m) = pl.get("model").and_then(|v| v.as_str()) {
                    if !m.is_empty() {
                        cur_model = m.to_string();
                        if first_known_model.is_none() {
                            first_known_model = Some(cur_model.clone());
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
                        lower
                    } else {
                        "未记录".into()
                    };
                }
                if let Some(cwd) = pl.get("cwd").and_then(|v| v.as_str()) {
                    if !cwd.is_empty() {
                        cur_project = project_of(cwd, home, home_str);
                        if sess_project == "未记录项目" {
                            sess_project = cur_project.clone();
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
                    .map(|s| s.to_string());
                let rec_model = pl
                    .get("model")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| cur_model.clone());
                tur_events.push(RawCodexTokenEvent {
                    response_id,
                    ts_ms: ms,
                    model: rec_model,
                    effort: cur_effort.clone(),
                    project: cur_project.clone(),
                    cur_total,
                    raw_in,
                    cache_read,
                    cache_write,
                    output,
                    reasoning,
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
                    let tname = pl
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_string();
                    tools.push(RawCodexTool {
                        ts_sec,
                        project: cur_project.clone(),
                        name: tname,
                    });
                    if let Some(s) = ts_sec {
                        activities.push((s, cur_project.clone()));
                    }
                } else if pt == "message" && pl.get("role").and_then(|v| v.as_str()) == Some("user")
                {
                    if title.is_empty() {
                        let pl_val = serde_json::Value::Object(pl.clone());
                        let txt = extract_human_text(&pl_val);
                        if !txt.is_empty() {
                            title = txt;
                        }
                    }
                    if let Some(s) = ts_sec {
                        activities.push((s, cur_project.clone()));
                    }
                } else if pt == "message" || pt == "agent_message" {
                    if let Some(s) = ts_sec {
                        activities.push((s, cur_project.clone()));
                    }
                }
            }
            "event_msg" => {
                let pt = pl.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if pt == "task_started" {
                    if let Some(s) = ts_sec {
                        entry = entry_label(&originator, &thread_source);
                        prompts.push(RawCodexPrompt {
                            ts_sec: s,
                            project: cur_project.clone(),
                            entry: entry.clone(),
                            count_prompt: thread_source != "guardian_review",
                        });
                        activities.push((s, cur_project.clone()));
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
                    if delta == 0 {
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
                    tc_events.push(RawCodexTokenEvent {
                        response_id: None,
                        ts_ms: ms,
                        model: cur_model.clone(),
                        effort: cur_effort.clone(),
                        project: cur_project.clone(),
                        cur_total,
                        raw_in,
                        cache_read,
                        cache_write,
                        output,
                        reasoning,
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
    if let Some(ref fm) = first_known_model {
        for ev in &mut token_events {
            if ev.model == "unknown" {
                ev.model = fm.clone();
            }
            if ev.project == "未记录项目" && sess_project != "未记录项目" {
                ev.project = sess_project.clone();
            }
        }
    }

    Some(ParsedCodexFile {
        sig,
        is_zst,
        sid,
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

pub fn sync_and_aggregate(
    cache: &mut HashMap<PathBuf, ParsedCodexFile>,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<CodexAggregateResult> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let home_str = home.to_string_lossy().to_string();
    let root = home.join(".codex");

    // 扫描 sessions 与 archived_sessions 并按会话 ID 去重，防止归档过渡期双份文件重复统计
    let mut by_sid: BTreeMap<String, (usize, u64, PathBuf)> = BTreeMap::new();
    for (prio, sub) in ["sessions", "archived_sessions"].iter().enumerate() {
        let base = root.join(sub);
        if !base.exists() {
            continue;
        }
        let mut sub_files: Vec<PathBuf> = WalkDir::new(&base)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .filter(|p| {
                let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                n.ends_with(".jsonl") || n.ends_with(".jsonl.zst")
            })
            .collect();
        sub_files.sort();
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
    let mut candidates: Vec<PathBuf> = by_sid.into_values().map(|(_, _, p)| p).collect();
    candidates.sort();

    let prev_len = cache.len();
    let live_set: HashSet<PathBuf> = candidates.iter().cloned().collect();
    cache.retain(|k, _| live_set.contains(k));
    let removed_any = cache.len() != prev_len;

    let mut to_parse: Vec<(PathBuf, FileSig)> = Vec::new();
    for p in &candidates {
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
        let parsed: Vec<(PathBuf, Option<ParsedCodexFile>)> = to_parse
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

    let mut seen_token_keys: HashSet<CodexDedupKey> = HashSet::new();
    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut auto_review_count: u64 = 0;
    let mut zst_count: u64 = 0;
    let mut unified_events: Vec<UnifiedCodexEvent> = Vec::new();

    // usage[(day, hr, proj, model, effort)] = [n, in, cr, cw, out, reason, cost, ci, ccr, ccw, co, long_cnt, cache_saved]
    #[allow(clippy::type_complexity)]
    let mut usage_map: HashMap<
        (String, u32, String, String, String),
        (
            u64,
            u64,
            u64,
            u64,
            u64,
            u64,
            f64,
            f64,
            f64,
            f64,
            f64,
            u64,
            f64,
        ),
    > = HashMap::new();
    let mut prompts_map: HashMap<(String, u32, String, String), u64> = HashMap::new();
    let mut tools_map: HashMap<(String, String, String), u64> = HashMap::new();
    // events[day] = (auto_review, compactions, aborts, long_ctx)
    let mut events_map: BTreeMap<String, (u64, u64, u64, u64)> = BTreeMap::new();
    let mut session_days: HashSet<(String, String)> = HashSet::new();
    let mut activity: Vec<(i64, String, String)> = Vec::new();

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
        reason: u64,
        cost: f64,
        long_ctx: u64,
        models: HashMap<String, u64>,
    }
    let mut sessions: HashMap<String, SessAcc> = HashMap::new();

    for p in &candidates {
        let Some(file) = cache.get(p) else { continue };
        if file.is_zst {
            zst_count += 1;
        }
        let sid = file.sid.clone();
        let sess = sessions.entry(sid.clone()).or_insert_with(|| SessAcc {
            id: sid.clone(),
            start_ts: file.start_ts,
            project: file.project.clone(),
            entry: file.entry.clone(),
            title: file.title.clone(),
            prompts: 0,
            requests: 0,
            tools: 0,
            inp: 0,
            cr: 0,
            cw: 0,
            out: 0,
            reason: 0,
            cost: 0.0,
            long_ctx: 0,
            models: HashMap::new(),
        });
        if let Some(st) = file.start_ts {
            if sess.start_ts.is_none_or(|cur| st < cur) {
                sess.start_ts = Some(st);
            }
        }
        if sess.project == "未记录项目" && file.project != "未记录项目" {
            sess.project = file.project.clone();
        }
        if sess.title.is_empty() && !file.title.is_empty() {
            sess.title = file.title.clone();
        }

        for &(s, ref proj) in &file.activities {
            activity.push((s, proj.clone(), sid.clone()));
        }
        for &s in &file.compactions {
            if let Some(dt) = Local.timestamp_opt(s, 0).single() {
                events_map
                    .entry(dt.format("%Y-%m-%d").to_string())
                    .or_insert((0, 0, 0, 0))
                    .1 += 1;
            }
        }
        for &s in &file.aborts {
            if let Some(dt) = Local.timestamp_opt(s, 0).single() {
                events_map
                    .entry(dt.format("%Y-%m-%d").to_string())
                    .or_insert((0, 0, 0, 0))
                    .2 += 1;
            }
        }
        for t in &file.tools {
            sess.tools += 1;
            if let Some(s) = t.ts_sec {
                if let Some(dt) = Local.timestamp_opt(s, 0).single() {
                    let day_str = dt.format("%Y-%m-%d").to_string();
                    *tools_map
                        .entry((day_str, t.project.clone(), t.name.clone()))
                        .or_insert(0) += 1;
                }
            }
        }
        for pr in &file.prompts {
            if let Some(dt) = Local.timestamp_opt(pr.ts_sec, 0).single() {
                let day_str = dt.format("%Y-%m-%d").to_string();
                session_days.insert((day_str.clone(), sid.clone()));
                if pr.count_prompt {
                    *prompts_map
                        .entry((day_str, dt.hour(), pr.project.clone(), pr.entry.clone()))
                        .or_insert(0) += 1;
                    sess.prompts += 1;
                }
            }
        }

        for ev in &file.token_events {
            let key = match &ev.response_id {
                Some(rid) => CodexDedupKey::ResponseId(rid.clone()),
                None => CodexDedupKey::Legacy(
                    sid.clone(),
                    ev.ts_ms,
                    ev.cur_total,
                    ev.raw_in,
                    ev.cache_read,
                    ev.output,
                ),
            };
            if !seen_token_keys.insert(key) {
                continue;
            }
            let Some(dt) = Local.timestamp_millis_opt(ev.ts_ms).single() else {
                continue;
            };
            let day_str = dt.format("%Y-%m-%d").to_string();
            activity.push((ev.ts_ms.div_euclid(1000), ev.project.clone(), sid.clone()));
            session_days.insert((day_str.clone(), sid.clone()));

            let is_auto_review = ev.model == "codex-auto-review";
            if is_auto_review {
                auto_review_count += 1;
                events_map.entry(day_str.clone()).or_insert((0, 0, 0, 0)).0 += 1;
            }

            // 未定价模型与自动审查均保留 Token 与请求统计，仅将费用计为 $0
            let cb = match pricing.openai_cost(
                &ev.model,
                ev.raw_in,
                ev.cache_read,
                ev.cache_write,
                ev.output,
            ) {
                Some(b) => b,
                None => {
                    if !is_auto_review {
                        *unpriced.entry(ev.model.clone()).or_insert(0) += 1;
                    }
                    CostBreakdown::default()
                }
            };

            let inp = ev
                .raw_in
                .saturating_sub(ev.cache_read.saturating_add(ev.cache_write));
            let cost = cb.total();

            if cb.long_ctx {
                events_map.entry(day_str.clone()).or_insert((0, 0, 0, 0)).3 += 1;
            }

            let b = usage_map
                .entry((
                    day_str.clone(),
                    dt.hour(),
                    ev.project.clone(),
                    ev.model.clone(),
                    ev.effort.clone(),
                ))
                .or_insert((0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0.0, 0, 0.0));
            b.0 += 1;
            b.1 += inp;
            b.2 += ev.cache_read;
            b.3 += ev.cache_write;
            b.4 += ev.output;
            b.5 += ev.reasoning;
            b.6 += cost;
            b.7 += cb.c_in;
            b.8 += cb.c_cr;
            b.9 += cb.c_cw;
            b.10 += cb.c_out;
            if cb.long_ctx {
                b.11 += 1;
            }
            b.12 += cb.cache_saved;

            sess.requests += 1;
            sess.inp += inp;
            sess.cr += ev.cache_read;
            sess.cw += ev.cache_write;
            sess.out += ev.output;
            sess.reason += ev.reasoning;
            sess.cost += cost;
            if cb.long_ctx {
                sess.long_ctx += 1;
            }
            *sess.models.entry(ev.model.clone()).or_insert(0) += 1;

            unified_events.push(UnifiedCodexEvent {
                session: sid.clone(),
                project: ev.project.clone(),
                session_title: if sess.title.is_empty() {
                    sid.chars().take(12).collect()
                } else {
                    sess.title.clone()
                },
                ts_ms: ev.ts_ms,
                date: day_str,
                model: ev.model.clone(),
                effort: ev.effort.clone(),
                input: inp,
                cache_read: ev.cache_read,
                cache_write: ev.cache_write,
                output: ev.output,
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
        let (t0, _, _) = &w[0];
        let (t1, proj, _) = &w[1];
        let gap = t1 - t0;
        if (0..=600).contains(&gap) {
            if let Some(dt0) = Local.timestamp_opt(*t0, 0).single() {
                let key = (dt0.format("%Y-%m-%d").to_string(), dt0.hour(), proj.clone());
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

    let mut valid_sessions: Vec<SessAcc> = sessions
        .into_values()
        .filter(|s| s.start_ts.is_some() && (s.requests > 0 || s.prompts > 0))
        .collect();
    valid_sessions.sort_by_key(|s| s.start_ts.unwrap_or(0));

    let mut first_day = today;
    for d in usage_map
        .keys()
        .map(|k| &k.0)
        .chain(prompts_map.keys().map(|k| &k.0))
        .chain(tools_map.keys().map(|k| &k.0))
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
    for ((_, _, proj, _), cnt) in &prompts_map {
        *proj_score.entry(proj.clone()).or_insert(0.0) += *cnt as f64 * 0.0001;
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

    let mut entry_score: HashMap<String, u64> = HashMap::new();
    for s in &valid_sessions {
        *entry_score.entry(s.entry.clone()).or_insert(0) += 1;
    }
    let mut entries: Vec<String> = entry_score.keys().cloned().collect();
    entries.sort_by(|a, b| entry_score[b].cmp(&entry_score[a]).then_with(|| a.cmp(b)));
    let entry_i: HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.clone(), i))
        .collect();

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
                day_idx(&d),
                hr,
                proj_i[&proj],
                model_i[&m],
                eff_idx(&eff),
                b.0,
                b.1,
                b.2,
                b.3,
                b.4,
                b.5,
                round4(b.6),
                round4(b.7),
                round4(b.8),
                round4(b.9),
                round4(b.10),
                b.11,
                round4(b.12),
            )
        })
        .collect();

    let prompt_rows = prompts_map
        .into_iter()
        .filter_map(|((d, hr, proj, ent), cnt)| {
            Some((
                day_idx(&d),
                hr,
                *proj_i.get(&proj)?,
                *entry_i.get(&ent)?,
                cnt,
            ))
        })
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
        .map(|(d, (ar, cmp, ab, lc))| (day_idx(&d), ar, cmp, ab, lc))
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, sid)| Some((day_idx(&d), *sess_i.get(&sid)?)))
        .collect();

    let session_rows = valid_sessions
        .into_iter()
        .map(|s| {
            let dt = Local
                .timestamp_opt(s.start_ts.unwrap_or(0), 0)
                .single()
                .unwrap_or_else(Local::now);
            let top_model = s
                .models
                .iter()
                .max_by_key(|(_, c)| *c)
                .and_then(|(m, _)| model_i.get(m).copied())
                .map(|i| i as i64)
                .unwrap_or(-1);
            let title = if s.title.is_empty() {
                s.id.chars().take(12).collect()
            } else {
                s.title
            };
            CodexSessionRow {
                proj_idx: *proj_i.get(&s.project).unwrap_or(&0),
                day_idx: day_idx(&dt.format("%Y-%m-%d").to_string()),
                hour: dt.hour(),
                entry_idx: *entry_i.get(&s.entry).unwrap_or(&0),
                prompts: s.prompts,
                active_min: round1(*active_sess.get(&s.id).unwrap_or(&0.0)),
                reqs: s.requests,
                tools: s.tools,
                r#in: s.inp,
                cr: s.cr,
                cw: s.cw,
                out: s.out,
                reason: s.reason,
                cost: round4(s.cost),
                long_ctx: s.long_ctx,
                top_model_idx: top_model,
                title,
            }
        })
        .collect();

    let detail = CodexDetail {
        first_day: first_day.format("%Y-%m-%d").to_string(),
        today: today.format("%Y-%m-%d").to_string(),
        day_count: (today - first_day).num_days() + 1,
        idle_gap_minutes: 10,
        files_scanned: candidates.len(),
        zst_files: zst_count as usize,
        unpriced: unpriced.clone(),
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

    Some(CodexAggregateResult {
        events: unified_events,
        detail,
        auto_review_count,
        zst_count,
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
