use super::common::{
    build_ranked_index, compute_active_minutes, day_offset, fallback_session_title, file_sig,
    find_first_day, find_git_root_path, list_files, round1, round2, round4, shorten_home,
    valid_agg_duration_ms, FileSig,
};
use super::UnifiedEvent;
use crate::models::{ClaudeDetail, ClaudeSessionRow, ClaudeUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const CLAUDE_EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "未记录"];

const SYSTEM_TEXT_PREFIXES: [&str; 6] = [
    "[Request interrupted",
    "<command-",
    "<local-command-",
    "<task-notification>",
    "<bash-stdout>",
    "<bash-stderr>",
];
const INTERRUPT_PREFIX: &str = "[Request interrupted";

#[derive(Debug, Clone)]
pub struct RawClaudeIter {
    pub model: String,
    pub input: u64,
    pub cache_read: u64,
    pub cw_5m: u64,
    pub cw_1h: u64,
    pub output: u64,
}

#[derive(Debug, Clone)]
pub enum RawClaudeRecord {
    AiTitle {
        uuid: Option<String>,
        session_id: String,
        title: String,
    },
    CustomTitle {
        uuid: Option<String>,
        session_id: String,
        title: String,
    },
    User {
        uuid: Option<String>,
        session_id: String,
        cwd: String,
        ts_ms: i64,
        is_prompt: bool,
        entrypoint: String,
        has_image: bool,
        is_interrupt: bool,
        lines_added: u64,
        lines_removed: u64,
    },
    Assistant {
        uuid: Option<String>,
        session_id: String,
        cwd: Option<String>,
        ts_ms: i64,
        /// 请求发起时刻（优先匹配 api-request.id，旧日志回退到紧邻前序 user 时间戳）
        req_start_ts_ms: Option<i64>,
        dedup_key: String,
        effort: String,
        /// 经过解析的迭代用量列表（常规为 1 项；发生拒绝回退等多轮服务端迭代时为多项）
        iterations: Vec<RawClaudeIter>,
        tool_names: Vec<String>,
    },
    System {
        uuid: Option<String>,
        ts_ms: i64,
        subtype: String,
    },
}

#[derive(Debug, Clone)]
pub struct ParsedClaudeFile {
    pub sig: FileSig,
    pub records: Vec<RawClaudeRecord>,
}

pub struct ClaudeAggregateResult {
    pub events: Vec<UnifiedEvent>,
    pub detail: ClaudeDetail,
    pub unpriced: BTreeMap<String, u64>,
}

fn entrypoint_label(ep: Option<&str>) -> String {
    match ep.unwrap_or("") {
        "claude-desktop" => "桌面版".into(),
        "cli" => "终端版".into(),
        "claude-vscode" => "VS Code".into(),
        "sdk-cli" => "SDK".into(),
        _ => "其他".into(),
    }
}

fn tool_display(name: &str) -> (String, String) {
    if let Some(rest) = name.strip_prefix("mcp__") {
        let (server, tool) = rest.split_once("__").unwrap_or((rest, ""));
        let srv_label = match server {
            "Claude_Browser" => "内置浏览器",
            "claude-in-chrome" | "Claude_in_Chrome" => "Chrome",
            "Claude_Preview" => "预览",
            "computer-use" => "电脑操作",
            "terminal" => "终端面板",
            "visualize" => "可视化",
            "mcp-registry" => "MCP 目录",
            other => other,
        };
        let cat = match server {
            "Claude_Browser" | "claude-in-chrome" | "Claude_in_Chrome" | "Claude_Preview" => {
                "浏览器"
            }
            "computer-use" => "电脑操作",
            "terminal" => "命令行",
            "ccd_turn" | "visualize" => "与你沟通",
            "ccd_session" | "ccd_session_mgmt" => "子代理与任务",
            _ => "其他",
        };
        return (format!("{} · {}", srv_label, tool), cat.into());
    }
    let cat = match name {
        "Bash" | "Monitor" | "TaskOutput" | "TaskStop" => "命令行",
        "Read" | "Grep" | "Glob" | "LS" | "NotebookRead" => "读文件与搜索",
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "改文件",
        "WebFetch" | "WebSearch" => "联网",
        "Agent" | "Explore" | "Workflow" | "SendMessage" | "ListAgents" | "TaskCreate"
        | "TaskUpdate" | "TaskList" => "子代理与任务",
        "AskUserQuestion" | "SendUserFile" | "EnterPlanMode" | "ExitPlanMode" | "Artifact" => {
            "与你沟通"
        }
        _ => "其他",
    };
    (name.to_string(), cat.into())
}

fn project_of(cwd: &str, home: &Path, cache: &mut HashMap<String, String>) -> String {
    if let Some(hit) = cache.get(cwd) {
        return hit.clone();
    }
    let base_cwd = cwd.split("/.claude/worktrees/").next().unwrap_or(cwd);
    let resolved = find_git_root_path(Path::new(base_cwd), home)
        .to_string_lossy()
        .into_owned();
    cache.insert(cwd.to_string(), resolved.clone());
    resolved
}

fn changed_lines(result: &serde_json::Map<String, serde_json::Value>) -> (u64, u64) {
    let Some(patch_arr) = result.get("structuredPatch").and_then(|v| v.as_array()) else {
        return (0, 0);
    };
    if result.get("type").and_then(|v| v.as_str()) == Some("create") && patch_arr.is_empty() {
        let content = result.get("content").and_then(|v| v.as_str()).unwrap_or("");
        return (content.lines().count() as u64, 0);
    }
    let mut added: u64 = 0;
    let mut removed: u64 = 0;
    for hunk in patch_arr {
        if let Some(lines) = hunk.get("lines").and_then(|v| v.as_array()) {
            for l in lines {
                if let Some(s) = l.as_str() {
                    if s.starts_with('+') {
                        added += 1;
                    } else if s.starts_with('-') {
                        removed += 1;
                    }
                }
            }
        }
    }
    (added, removed)
}

fn first_text_and_flags(content: Option<&serde_json::Value>) -> (String, bool, bool) {
    match content {
        Some(serde_json::Value::String(s)) => (s.trim().to_string(), false, false),
        Some(serde_json::Value::Array(arr)) => {
            let mut has_tool_result = false;
            let mut has_image = false;
            let mut first = String::new();
            for block in arr {
                let typ = block.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if typ == "tool_result" {
                    has_tool_result = true;
                } else if typ == "image" {
                    has_image = true;
                } else if typ == "text" && first.is_empty() {
                    if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                        let trimmed = t.trim();
                        if !trimmed.is_empty() {
                            first = trimmed.to_string();
                        }
                    }
                }
            }
            (first, has_tool_result, has_image)
        }
        _ => (String::new(), false, false),
    }
}

fn parse_usage_iter(
    obj: &serde_json::Map<String, serde_json::Value>,
    fallback_model: &str,
) -> Option<RawClaudeIter> {
    let model = obj
        .get("model")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty() && *s != "<synthetic>")
        .unwrap_or(fallback_model);
    if model.is_empty() || model == "<synthetic>" {
        return None;
    }
    let input = obj
        .get("input_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let cache_read = obj
        .get("cache_read_input_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let cw_tot = obj
        .get("cache_creation_input_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let cc = obj.get("cache_creation").and_then(|v| v.as_object());
    let mut cw_5m = cc
        .and_then(|c| c.get("ephemeral_5m_input_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let cw_1h = cc
        .and_then(|c| c.get("ephemeral_1h_input_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if cw_5m == 0 && cw_1h == 0 && cw_tot > 0 {
        cw_5m = cw_tot;
    }
    let output = obj
        .get("output_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    Some(RawClaudeIter {
        model: model.to_string(),
        input,
        cache_read,
        cw_5m,
        cw_1h,
        output,
    })
}

fn parse_single_file(path: &Path, sig: FileSig) -> Option<ParsedClaudeFile> {
    let raw = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let fname = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let file_stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut records = Vec::new();
    let mut api_req_ts: HashMap<String, i64> = HashMap::new();
    let mut last_input_ts: Option<i64> = None;

    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let Ok(d) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let uuid = d
            .get("uuid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let kind = d.get("type").and_then(|v| v.as_str()).unwrap_or("");

        if kind == "ai-title" {
            if let (Some(sid), Some(title)) = (
                d.get("sessionId").and_then(|v| v.as_str()),
                d.get("aiTitle").and_then(|v| v.as_str()),
            ) {
                records.push(RawClaudeRecord::AiTitle {
                    uuid,
                    session_id: sid.to_string(),
                    title: title.to_string(),
                });
            }
            continue;
        }
        if kind == "custom-title" {
            if let (Some(sid), Some(title)) = (
                d.get("sessionId").and_then(|v| v.as_str()),
                d.get("customTitle").and_then(|v| v.as_str()),
            ) {
                records.push(RawClaudeRecord::CustomTitle {
                    uuid,
                    session_id: sid.to_string(),
                    title: title.to_string(),
                });
            }
            continue;
        }

        let Some(ts_str) = d.get("timestamp").and_then(|v| v.as_str()) else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(ts_str) else {
            continue;
        };
        let ts_ms = dt.timestamp_millis();

        if kind == "api-request" {
            if let Some(id) = d
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                api_req_ts.insert(id.to_string(), ts_ms);
            }
            continue;
        }

        if kind == "system" {
            if let Some(sub) = d.get("subtype").and_then(|v| v.as_str()) {
                if sub == "api_error" {
                    // API 报错重试后，下一轮请求起点从报错时刻之后起算，避免混入前次失败耗时
                    last_input_ts = Some(ts_ms);
                }
                if d.get("cwd").is_some()
                    && matches!(
                        sub,
                        "api_error" | "compact_boundary" | "model_refusal_fallback"
                    )
                {
                    records.push(RawClaudeRecord::System {
                        uuid,
                        ts_ms,
                        subtype: sub.to_string(),
                    });
                }
            }
            continue;
        }

        if kind == "user" {
            last_input_ts = Some(ts_ms);
            let Some(cwd) = d.get("cwd").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(sid) = d.get("sessionId").and_then(|v| v.as_str()) else {
                continue;
            };
            let content = d.get("message").and_then(|m| m.get("content"));
            let (first_text, has_tool_result, has_image) = first_text_and_flags(content);

            let is_meta = d.get("isMeta").and_then(|v| v.as_bool()).unwrap_or(false);
            let is_sidechain = d
                .get("isSidechain")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let is_compact = d
                .get("isCompactSummary")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let origin_kind = d
                .get("origin")
                .and_then(|o| o.get("kind"))
                .and_then(|v| v.as_str())
                .unwrap_or("human");

            let is_prompt = if is_meta
                || is_sidechain
                || is_compact
                || origin_kind != "human"
                || has_tool_result
            {
                false
            } else if !first_text.is_empty() {
                !SYSTEM_TEXT_PREFIXES
                    .iter()
                    .any(|pre| first_text.starts_with(pre))
            } else {
                has_image
            };
            let is_interrupt = !is_prompt && first_text.starts_with(INTERRUPT_PREFIX);

            let (lines_added, lines_removed) = d
                .get("toolUseResult")
                .and_then(|v| v.as_object())
                .map(changed_lines)
                .unwrap_or((0, 0));

            records.push(RawClaudeRecord::User {
                uuid,
                session_id: sid.to_string(),
                cwd: cwd.to_string(),
                ts_ms,
                is_prompt,
                entrypoint: entrypoint_label(d.get("entrypoint").and_then(|v| v.as_str())),
                has_image,
                is_interrupt,
                lines_added,
                lines_removed,
            });
            continue;
        }

        let Some(msg) = d.get("message").and_then(|v| v.as_object()) else {
            continue;
        };
        let usage = msg.get("usage").and_then(|v| v.as_object());
        let mut tool_names = Vec::new();
        if kind == "assistant" {
            if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
                for block in arr {
                    if block.get("type").and_then(|v| v.as_str()) == Some("tool_use") {
                        if let Some(name) = block.get("name").and_then(|v| v.as_str()) {
                            tool_names.push(name.to_string());
                        }
                    }
                }
            }
        }

        if usage.is_none() && tool_names.is_empty() && kind != "assistant" {
            continue;
        }

        let model_raw = msg.get("model").and_then(|v| v.as_str()).unwrap_or("");
        let mut iterations = Vec::new();
        if let Some(u) = usage {
            let multi_iters = u
                .get("iterations")
                .and_then(|v| v.as_array())
                .filter(|arr| arr.len() >= 2);
            if let Some(arr) = multi_iters {
                for item in arr {
                    if let Some(obj) = item.as_object() {
                        if let Some(parsed) = parse_usage_iter(obj, model_raw) {
                            iterations.push(parsed);
                        }
                    }
                }
            }
            if iterations.is_empty() {
                if let Some(parsed) = parse_usage_iter(u, model_raw) {
                    iterations.push(parsed);
                }
            }
        }

        let tot_out: u64 = iterations.iter().map(|it| it.output).sum();
        let req_id = d.get("requestId").and_then(|v| v.as_str()).unwrap_or("");
        let msg_id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let dedup_key = if !req_id.is_empty() || !msg_id.is_empty() {
            format!("{}|{}", req_id, msg_id)
        } else {
            format!("{}:{}:{}", fname, ts_str, tot_out)
        };

        let effort_raw = d.get("effort").and_then(|v| v.as_str()).unwrap_or("未记录");
        let effort = if CLAUDE_EFFORTS.contains(&effort_raw) {
            effort_raw.to_string()
        } else {
            "未记录".to_string()
        };

        let session_id = d
            .get("sessionId")
            .and_then(|v| v.as_str())
            .unwrap_or(&file_stem)
            .to_string();

        let req_start_ts_ms = d
            .get("requestRef")
            .and_then(|v| v.as_str())
            .and_then(|rref| api_req_ts.get(rref).copied())
            .or(last_input_ts);

        records.push(RawClaudeRecord::Assistant {
            uuid,
            session_id,
            cwd: d.get("cwd").and_then(|v| v.as_str()).map(|s| s.to_string()),
            ts_ms,
            req_start_ts_ms,
            dedup_key,
            effort,
            iterations,
            tool_names,
        });
    }

    Some(ParsedClaudeFile { sig, records })
}

pub fn sync_and_aggregate(
    cache: &mut HashMap<PathBuf, ParsedClaudeFile>,
    home: &Path,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<ClaudeAggregateResult> {
    let base = home.join(".claude/projects");

    let mut files: Vec<PathBuf> = if home.as_os_str().is_empty() {
        Vec::new()
    } else {
        // 目录列举出错时沿用已缓存的文件，避免瞬态失败清空数据
        list_files(&base, usize::MAX, |p| {
            p.extension().and_then(|s| s.to_str()) == Some("jsonl")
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
        let parsed: Vec<(PathBuf, Option<ParsedClaudeFile>)> = to_parse
            .into_par_iter()
            .map(|(p, sig)| {
                let res = parse_single_file(&p, sig);
                (p, res)
            })
            .collect();
        for (p, item) in parsed {
            if let Some(f) = item {
                cache.insert(p, f);
            }
        }
    }

    let mut seen_uuids: HashSet<String> = HashSet::new();
    let mut proj_cache: HashMap<String, String> = HashMap::new();
    let mut session_roots: HashMap<String, String> = HashMap::new();

    let project_for = |cwd: &str,
                       session: &str,
                       session_roots: &mut HashMap<String, String>,
                       proj_cache: &mut HashMap<String, String>|
     -> String {
        let root = session_roots
            .entry(session.to_string())
            .or_insert_with(|| project_of(cwd, home, proj_cache))
            .clone();
        let cwd_path = Path::new(cwd);
        let root_path = Path::new(&root);
        if cwd_path == root_path
            || cwd_path.starts_with(root_path)
            || (!home.as_os_str().is_empty() && !cwd_path.starts_with(home))
        {
            root
        } else {
            project_of(cwd, home, proj_cache)
        }
    };

    let mut titles: HashMap<String, String> = HashMap::new();
    let mut custom_titles: HashMap<String, String> = HashMap::new();
    let mut prompts_map: HashMap<(String, u32, String, String), u64> = HashMap::new();
    let mut lines_map: HashMap<(String, u32, String), (u64, u64)> = HashMap::new();
    let mut tools_map: HashMap<(String, String, String), u64> = HashMap::new();
    // events[day] = [interrupts, api_errors, compactions, refusals, images]
    let mut events_map: BTreeMap<String, [u64; 5]> = BTreeMap::new();
    let mut session_days: HashSet<(String, String)> = HashSet::new();
    let mut activity: Vec<(i64, String, String)> = Vec::new();

    struct SessMeta {
        project: String,
        start_ts: i64,
        prompts: u64,
    }
    let mut sessions: HashMap<String, SessMeta> = HashMap::new();

    struct DedupUsage {
        session_id: String,
        project: Option<String>,
        ts_ms: i64,
        end_ts_ms: i64,
        req_start_ts_ms: Option<i64>,
        effort: String,
        iterations: Vec<RawClaudeIter>,
    }
    impl DedupUsage {
        fn rank(&self) -> (u64, u64, usize) {
            let out: u64 = self.iterations.iter().map(|i| i.output).sum();
            let inp: u64 = self
                .iterations
                .iter()
                .map(|i| i.input + i.cache_read + i.cw_5m + i.cw_1h)
                .sum();
            (out, inp, self.iterations.len())
        }
    }
    let mut usage_dedup: HashMap<String, DedupUsage> = HashMap::new();

    for p in &files {
        let Some(file) = cache.get(p) else { continue };
        for rec in &file.records {
            match rec {
                RawClaudeRecord::AiTitle {
                    uuid,
                    session_id,
                    title,
                } => {
                    if let Some(u) = uuid {
                        if !seen_uuids.insert(u.clone()) {
                            continue;
                        }
                    }
                    titles.insert(session_id.clone(), title.clone());
                }
                RawClaudeRecord::CustomTitle {
                    uuid,
                    session_id,
                    title,
                } => {
                    if let Some(u) = uuid {
                        if !seen_uuids.insert(u.clone()) {
                            continue;
                        }
                    }
                    custom_titles.insert(session_id.clone(), title.clone());
                }
                RawClaudeRecord::System {
                    uuid,
                    ts_ms,
                    subtype,
                } => {
                    if let Some(u) = uuid {
                        if !seen_uuids.insert(u.clone()) {
                            continue;
                        }
                    }
                    if let Some(dt) = Local.timestamp_millis_opt(*ts_ms).single() {
                        let day_str = dt.format("%Y-%m-%d").to_string();
                        let e = events_map.entry(day_str).or_insert([0; 5]);
                        match subtype.as_str() {
                            "api_error" => e[1] += 1,
                            "compact_boundary" => e[2] += 1,
                            "model_refusal_fallback" => e[3] += 1,
                            _ => {}
                        }
                    }
                }
                RawClaudeRecord::User {
                    uuid,
                    session_id,
                    cwd,
                    ts_ms,
                    is_prompt,
                    entrypoint,
                    has_image,
                    is_interrupt,
                    lines_added,
                    lines_removed,
                } => {
                    if let Some(u) = uuid {
                        if !seen_uuids.insert(u.clone()) {
                            continue;
                        }
                    }
                    let Some(dt) = Local.timestamp_millis_opt(*ts_ms).single() else {
                        continue;
                    };
                    let day_str = dt.format("%Y-%m-%d").to_string();
                    let project = project_for(cwd, session_id, &mut session_roots, &mut proj_cache);
                    activity.push((ts_ms.div_euclid(1000), project.clone(), session_id.clone()));

                    if *is_prompt {
                        *prompts_map
                            .entry((
                                day_str.clone(),
                                dt.hour(),
                                project.clone(),
                                entrypoint.clone(),
                            ))
                            .or_insert(0) += 1;
                        session_days.insert((day_str.clone(), session_id.clone()));
                        let info = sessions
                            .entry(session_id.clone())
                            .or_insert_with(|| SessMeta {
                                project: project.clone(),
                                start_ts: ts_ms.div_euclid(1000),
                                prompts: 0,
                            });
                        info.prompts += 1;
                        if ts_ms.div_euclid(1000) < info.start_ts {
                            info.start_ts = ts_ms.div_euclid(1000);
                        }
                        if *has_image {
                            events_map.entry(day_str.clone()).or_insert([0; 5])[4] += 1;
                        }
                    } else if *is_interrupt {
                        events_map.entry(day_str.clone()).or_insert([0; 5])[0] += 1;
                    }

                    if *lines_added > 0 || *lines_removed > 0 {
                        let b = lines_map
                            .entry((day_str, dt.hour(), project))
                            .or_insert((0, 0));
                        b.0 += *lines_added;
                        b.1 += *lines_removed;
                    }
                }
                RawClaudeRecord::Assistant {
                    uuid,
                    session_id,
                    cwd,
                    ts_ms,
                    req_start_ts_ms,
                    dedup_key,
                    effort,
                    iterations,
                    tool_names,
                } => {
                    let Some(dt) = Local.timestamp_millis_opt(*ts_ms).single() else {
                        continue;
                    };
                    let day_str = dt.format("%Y-%m-%d").to_string();
                    let proj_opt = cwd
                        .as_deref()
                        .map(|c| project_for(c, session_id, &mut session_roots, &mut proj_cache));

                    // 流式写入同一 requestId|msg_id 时按 (output, total_in, iter_count) 取最完整终帧，
                    // 先于 uuid 去重执行，避免不同 chunk 的 uuid 影响终帧合并；工具与活跃度仍在下方按 uuid 去重。
                    if !iterations.is_empty() {
                        let cand = DedupUsage {
                            session_id: session_id.clone(),
                            project: proj_opt.clone(),
                            ts_ms: *ts_ms,
                            end_ts_ms: *ts_ms,
                            req_start_ts_ms: *req_start_ts_ms,
                            effort: effort.clone(),
                            iterations: iterations.clone(),
                        };
                        match usage_dedup.get_mut(dedup_key) {
                            None => {
                                usage_dedup.insert(dedup_key.clone(), cand);
                            }
                            Some(prev) => {
                                let merged_end = prev.end_ts_ms.max(*ts_ms);
                                let merged_start = prev.req_start_ts_ms.or(*req_start_ts_ms);
                                let cr = cand.rank();
                                let pr = prev.rank();
                                let replace = cr > pr
                                    || (cr == pr
                                        && prev.project.is_none()
                                        && cand.project.is_some());
                                if replace {
                                    *prev = cand;
                                }
                                prev.end_ts_ms = merged_end;
                                prev.req_start_ts_ms = merged_start;
                            }
                        }
                    }

                    if let Some(u) = uuid {
                        if !seen_uuids.insert(u.clone()) {
                            continue;
                        }
                    }
                    if let Some(project) = proj_opt {
                        activity.push((
                            ts_ms.div_euclid(1000),
                            project.clone(),
                            session_id.clone(),
                        ));
                        for tname in tool_names {
                            *tools_map
                                .entry((day_str.clone(), project.clone(), tname.clone()))
                                .or_insert(0) += 1;
                        }
                    }
                }
            }
        }
    }

    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut unified_events: Vec<UnifiedEvent> = Vec::new();
    #[derive(Default)]
    struct ClaudeUsageBucket {
        n: u64,
        inp: u64,
        cw5: u64,
        cw1: u64,
        cr: u64,
        out: u64,
        cost: f64,
        ci: f64,
        ccr: f64,
        ccw: f64,
        co: f64,
        cache_saved: f64,
        tps_out: u64,
        tps_ms: u64,
    }
    let mut usage_map: HashMap<(String, u32, String, String), ClaudeUsageBucket> = HashMap::new();
    let mut effort_map: HashMap<(String, String, String), u64> = HashMap::new();

    #[derive(Default)]
    struct SessUsageAcc {
        reqs: u64,
        inp: u64,
        cw5: u64,
        cw1: u64,
        cr: u64,
        out: u64,
        cost: f64,
    }
    let mut session_usage: HashMap<String, SessUsageAcc> = HashMap::new();

    for rec in usage_dedup.into_values() {
        let Some(end_dt) = Local.timestamp_millis_opt(rec.end_ts_ms).single() else {
            continue;
        };
        let end_date = end_dt.format("%Y-%m-%d").to_string();
        let end_hour = end_dt.hour();

        let raw_title = custom_titles
            .get(&rec.session_id)
            .or_else(|| titles.get(&rec.session_id))
            .map(String::as_str)
            .unwrap_or("");
        let title = fallback_session_title(raw_title, &rec.session_id);
        let proj_raw = rec
            .project
            .clone()
            .or_else(|| session_roots.get(&rec.session_id).cloned())
            .unwrap_or_else(|| "未记录项目".into());

        // 确保纯自动/无显式提问会话也纳入 sessions 列表与 session_days
        let ts_sec = rec.ts_ms.div_euclid(1000);
        session_days.insert((end_date.clone(), rec.session_id.clone()));
        let info = sessions
            .entry(rec.session_id.clone())
            .or_insert_with(|| SessMeta {
                project: proj_raw.clone(),
                start_ts: ts_sec,
                prompts: 0,
            });
        if ts_sec < info.start_ts {
            info.start_ts = ts_sec;
        }

        // 多轮服务端内部迭代（拒绝回退）无法按单次耗时拆分到各子迭代，仅对常规单迭代记录耗时
        let single_iter_e2e = if rec.iterations.len() == 1 {
            rec.req_start_ts_ms
                .filter(|&st| rec.end_ts_ms > st)
                .map(|st| (rec.end_ts_ms - st) as u64)
        } else {
            None
        };

        let proj_short = shorten_home(Path::new(&proj_raw), home);

        for iter in rec.iterations {
            let cb = match pricing.claude_cost(
                &iter.model,
                iter.input,
                iter.cw_5m,
                iter.cw_1h,
                iter.cache_read,
                iter.output,
            ) {
                Some(b) => b,
                None => {
                    *unpriced.entry(iter.model.clone()).or_insert(0) += 1;
                    CostBreakdown::default()
                }
            };
            let cost = cb.total();
            let cache_write = iter.cw_5m + iter.cw_1h;

            unified_events.push(UnifiedEvent {
                platform: "claude",
                requests: 1,
                session: rec.session_id.clone(),
                project: proj_short.clone(),
                session_title: title.clone(),
                ts_ms: rec.end_ts_ms,
                date: end_date.clone(),
                model: iter.model.clone(),
                effort: rec.effort.clone(),
                input: iter.input,
                cache_read: iter.cache_read,
                cache_write,
                output: iter.output,
                cost,
                ci: cb.c_in,
                ccr: cb.c_cr,
                ccw: cb.c_cw,
                co: cb.c_out,
                e2e_ms: single_iter_e2e,
                decode_ms: None,
                ttft_ms: None,
            });

            let row = usage_map
                .entry((
                    end_date.clone(),
                    end_hour,
                    proj_raw.clone(),
                    iter.model.clone(),
                ))
                .or_default();
            row.n += 1;
            row.inp += iter.input;
            row.cw5 += iter.cw_5m;
            row.cw1 += iter.cw_1h;
            row.cr += iter.cache_read;
            row.out += iter.output;
            row.cost += cost;
            row.ci += cb.c_in;
            row.ccr += cb.c_cr;
            row.ccw += cb.c_cw;
            row.co += cb.c_out;
            row.cache_saved += cb.cache_saved;
            if let Some(ms) = valid_agg_duration_ms(iter.output, single_iter_e2e) {
                row.tps_out += iter.output;
                row.tps_ms += ms;
            }

            *effort_map
                .entry((end_date.clone(), iter.model, rec.effort.clone()))
                .or_insert(0) += 1;

            let su = session_usage.entry(rec.session_id.clone()).or_default();
            su.reqs += 1;
            su.inp += iter.input;
            su.cw5 += iter.cw_5m;
            su.cw1 += iter.cw_1h;
            su.cr += iter.cache_read;
            su.out += iter.output;
            su.cost += cost;
        }
    }

    let active_stats = compute_active_minutes(&mut activity);
    let first_day = find_first_day(
        today,
        prompts_map
            .keys()
            .map(|k| k.0.as_str())
            .chain(usage_map.keys().map(|k| k.0.as_str()))
            .chain(tools_map.keys().map(|k| k.0.as_str())),
    );

    let mut proj_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, proj, _), r) in &usage_map {
        *proj_score.entry(proj.clone()).or_insert(0) += r.inp + r.cw5 + r.cw1 + r.cr + r.out;
    }
    for s in sessions.values() {
        proj_score.entry(s.project.clone()).or_insert(0);
    }
    for (_, _, proj, _) in prompts_map.keys() {
        proj_score.entry(proj.clone()).or_insert(0);
    }
    for (_, _, proj) in active_stats.by_slot.keys().chain(lines_map.keys()) {
        proj_score.entry(proj.clone()).or_insert(0);
    }
    for (_, proj, _) in tools_map.keys() {
        proj_score.entry(proj.clone()).or_insert(0);
    }
    let (projects_raw, proj_i) = build_ranked_index(proj_score);
    let projects_disp: Vec<String> = projects_raw
        .iter()
        .map(|p| shorten_home(Path::new(p), home))
        .collect();

    let mut model_tokens: HashMap<String, u64> = HashMap::new();
    for ((_, _, _, m), row) in &usage_map {
        *model_tokens.entry(m.clone()).or_insert(0) +=
            row.inp + row.cw5 + row.cw1 + row.cr + row.out;
    }
    let (model_ids, model_i) = build_ranked_index(model_tokens);
    let models_disp: Vec<String> = model_ids
        .iter()
        .map(|m| pricing.claude_display(m))
        .collect();

    let mut tool_counts: HashMap<String, u64> = HashMap::new();
    for ((_, _, t), cnt) in &tools_map {
        *tool_counts.entry(t.clone()).or_insert(0) += *cnt;
    }
    let (tools, tool_i) = build_ranked_index(tool_counts);

    let entry_order = ["桌面版", "终端版", "VS Code", "SDK", "其他"];
    let mut entries: Vec<String> = prompts_map
        .keys()
        .map(|k| k.3.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    entries.sort_by_key(|e| {
        entry_order
            .iter()
            .position(|&x| x == e)
            .unwrap_or(entry_order.len())
    });
    let entry_i: HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.clone(), i))
        .collect();

    let mut session_ids: Vec<String> = sessions.keys().cloned().collect();
    session_ids.sort_by(|a, b| {
        sessions[a]
            .start_ts
            .cmp(&sessions[b].start_ts)
            .then_with(|| a.cmp(b))
    });
    let sess_i: HashMap<String, usize> = session_ids
        .iter()
        .enumerate()
        .map(|(i, sid)| (sid.clone(), i))
        .collect();

    let eff_idx = |e: &str| -> usize {
        CLAUDE_EFFORTS
            .iter()
            .position(|&x| x == e)
            .unwrap_or(CLAUDE_EFFORTS.len() - 1)
    };

    let prompt_rows = prompts_map
        .into_iter()
        .filter_map(|((d, hr, proj, ent), cnt)| {
            Some((
                day_offset(first_day, &d),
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
                day_offset(first_day, &d),
                hr,
                *proj_i.get(&proj)?,
                round2(mins),
            ))
        })
        .collect();

    let usage_rows = usage_map
        .into_iter()
        .filter_map(|((d, hr, proj, m), r)| {
            Some(ClaudeUsageRow(
                day_offset(first_day, &d),
                hr,
                *proj_i.get(&proj)?,
                *model_i.get(&m)?,
                r.n,
                r.inp,
                r.cw5,
                r.cw1,
                r.cr,
                r.out,
                round4(r.cost),
                round4(r.ci),
                round4(r.ccr),
                round4(r.ccw),
                round4(r.co),
                round4(r.cache_saved),
                r.tps_out,
                r.tps_ms,
            ))
        })
        .collect();

    let line_rows = lines_map
        .into_iter()
        .filter_map(|((d, hr, proj), (a, r))| {
            Some((day_offset(first_day, &d), hr, *proj_i.get(&proj)?, a, r))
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

    let effort_rows = effort_map
        .into_iter()
        .filter_map(|((d, m, eff), cnt)| {
            Some((
                day_offset(first_day, &d),
                *model_i.get(&m)?,
                eff_idx(&eff),
                cnt,
            ))
        })
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, sid)| Some((day_offset(first_day, &d), *sess_i.get(&sid)?)))
        .collect();

    let event_rows = events_map
        .into_iter()
        .map(|(d, arr)| {
            (
                day_offset(first_day, &d),
                arr[0],
                arr[1],
                arr[2],
                arr[3],
                arr[4],
            )
        })
        .collect();

    let session_rows = session_ids
        .into_iter()
        .map(|sid| {
            let info = &sessions[&sid];
            let dt = Local
                .timestamp_opt(info.start_ts, 0)
                .single()
                .unwrap_or_else(Local::now);
            let su = session_usage.get(&sid);
            let raw_title = custom_titles
                .get(&sid)
                .or_else(|| titles.get(&sid))
                .map(String::as_str)
                .unwrap_or("");
            let title = fallback_session_title(raw_title, &sid);
            ClaudeSessionRow {
                proj_idx: proj_i[&info.project],
                day_idx: day_offset(first_day, &dt.format("%Y-%m-%d").to_string()),
                hour: dt.hour(),
                minute: dt.minute(),
                prompts: info.prompts,
                active_min: round1(*active_stats.by_session.get(&sid).unwrap_or(&0.0)),
                reqs: su.map_or(0, |u| u.reqs),
                r#in: su.map_or(0, |u| u.inp),
                cw_5m: su.map_or(0, |u| u.cw5),
                cw_1h: su.map_or(0, |u| u.cw1),
                cr: su.map_or(0, |u| u.cr),
                out: su.map_or(0, |u| u.out),
                cost: round4(su.map_or(0.0, |u| u.cost)),
                id: sid,
                title,
            }
        })
        .collect();

    let detail = ClaudeDetail {
        first_day: first_day.format("%Y-%m-%d").to_string(),
        today: today.format("%Y-%m-%d").to_string(),
        day_count: (today - first_day).num_days() + 1,
        projects: projects_disp,
        models: models_disp,
        tools: tools.into_iter().map(|t| tool_display(&t)).collect(),
        entries,
        efforts: CLAUDE_EFFORTS.iter().map(|s| s.to_string()).collect(),
        prompts: prompt_rows,
        active: active_rows,
        usage: usage_rows,
        lines: line_rows,
        tool_calls: tool_rows,
        effort_calls: effort_rows,
        session_days: session_day_rows,
        events: event_rows,
        sessions: session_rows,
    };

    Some(ClaudeAggregateResult {
        events: unified_events,
        detail,
        unpriced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig() -> FileSig {
        FileSig {
            mtime_ms: 1,
            size: 1,
        }
    }

    #[test]
    fn verify_claude_parse_prompts_request_start_and_iterations() {
        let dir = std::env::temp_dir().join(format!("tokenbar_claude_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sess-1.jsonl");
        let lines = [
            r#"{"type":"ai-title","sessionId":"sess-1","aiTitle":"修复登录"}"#,
            r#"{"type":"user","uuid":"u1","sessionId":"sess-1","cwd":"/Users/alice/app","entrypoint":"cli","timestamp":"2026-12-05T04:00:00.000Z","message":{"content":"修复登录"}}"#,
            r#"{"type":"api-request","id":"r1","timestamp":"2026-12-05T04:00:00.500Z"}"#,
            r#"{"type":"assistant","uuid":"a1","sessionId":"sess-1","requestRef":"r1","requestId":"req1","effort":"high","timestamp":"2026-12-05T04:00:05.000Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":10,"cache_creation_input_tokens":40,"output_tokens":20},"content":[{"type":"tool_use","name":"Edit"}]}}"#,
            r#"{"type":"user","uuid":"u2","sessionId":"sess-1","cwd":"/Users/alice/app","timestamp":"2026-12-05T04:00:10.000Z","message":{"content":[{"type":"tool_result"}]},"toolUseResult":{"structuredPatch":[{"lines":["+a","+b","-c"]}]}}"#,
            r#"{"type":"user","uuid":"u3","sessionId":"sess-1","cwd":"/Users/alice/app","timestamp":"2026-12-05T04:00:20.000Z","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
            r#"{"type":"user","uuid":"u4","sessionId":"sess-1","cwd":"/Users/alice/app","timestamp":"2026-12-05T04:00:30.000Z","message":{"content":[{"type":"image"}]}}"#,
            r#"{"type":"assistant","uuid":"a2","sessionId":"sess-1","requestId":"req2","effort":"turbo","timestamp":"2026-12-05T04:00:40.000Z","message":{"id":"m2","model":"claude-opus-5-5","usage":{"iterations":[{"input_tokens":5,"output_tokens":1},{"model":"claude-sonnet-5-5","input_tokens":7,"output_tokens":3}]}}}"#,
            r#"{"type":"assistant","uuid":"a3","sessionId":"sess-1","timestamp":"2026-12-05T04:00:50.000Z","message":{"model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}}}"#,
        ];
        fs::write(&path, lines.join("\n")).unwrap();

        let parsed = parse_single_file(&path, sig()).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(parsed.records.len(), 8);
        assert!(matches!(
            &parsed.records[0],
            RawClaudeRecord::AiTitle { title, .. } if title == "修复登录"
        ));

        let users: Vec<(bool, bool, bool, u64, u64)> = parsed
            .records
            .iter()
            .filter_map(|r| match r {
                RawClaudeRecord::User {
                    is_prompt,
                    has_image,
                    is_interrupt,
                    lines_added,
                    lines_removed,
                    ..
                } => Some((
                    *is_prompt,
                    *has_image,
                    *is_interrupt,
                    *lines_added,
                    *lines_removed,
                )),
                _ => None,
            })
            .collect();
        // 文本提问、工具结果回传、用户中断、纯图片提问
        assert_eq!(
            users,
            vec![
                (true, false, false, 0, 0),
                (false, false, false, 2, 1),
                (false, false, true, 0, 0),
                (true, true, false, 0, 0),
            ]
        );

        let assistants: Vec<_> = parsed
            .records
            .iter()
            .filter_map(|r| match r {
                RawClaudeRecord::Assistant {
                    req_start_ts_ms,
                    dedup_key,
                    effort,
                    iterations,
                    tool_names,
                    ..
                } => Some((req_start_ts_ms, dedup_key, effort, iterations, tool_names)),
                _ => None,
            })
            .collect();
        assert_eq!(assistants.len(), 3);
        let t0 = 1_796_443_200_000;

        // 优先匹配 api-request 的发起时刻；仅有 cache_creation 总量时计入 5 分钟缓存写
        let (start, key, effort, iters, tools) = &assistants[0];
        assert_eq!(**start, Some(t0 + 500));
        assert_eq!(key.as_str(), "req1|m1");
        assert_eq!(effort.as_str(), "high");
        assert_eq!(iters.len(), 1);
        assert_eq!((iters[0].cw_5m, iters[0].cw_1h), (40, 0));
        assert_eq!(tools.as_slice(), ["Edit"]);

        // 无 requestRef 时回退到最近一次用户输入；多轮迭代逐项记录，缺省模型沿用消息模型
        let (start, _, effort, iters, _) = &assistants[1];
        assert_eq!(**start, Some(t0 + 30_000));
        assert_eq!(effort.as_str(), "未记录");
        let models: Vec<&str> = iters.iter().map(|it| it.model.as_str()).collect();
        assert_eq!(models, ["claude-opus-5-5", "claude-sonnet-5-5"]);

        // <synthetic> 占位回复不产生用量
        assert!(assistants[2].3.is_empty());
    }
}
