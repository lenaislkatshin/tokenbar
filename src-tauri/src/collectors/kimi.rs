use super::common::{file_meta_sig, read_dir_entries, read_text_if_exists, resolve_project_root};
use super::thinking_agent::{
    self, AgentEvent, AgentEventKind, AgentPrompt, AgentRecords, AgentRequest, AgentSession,
    AgentToolCall, ThinkingAgentAggregate, ThinkingAgentSpec,
};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, NaiveDate};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const SPEC: ThinkingAgentSpec = ThinkingAgentSpec {
    platform: "kimi",
    orphan_project: "未记录项目",
    cost: request_cost,
    tool_category,
};

fn request_cost(pricing: &PricingTable, a: &AgentRequest) -> Option<CostBreakdown> {
    pricing.kimi_cost(
        &a.model,
        a.ts_ms,
        a.inp,
        a.cache_read,
        a.cache_write,
        a.output,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KimiSessionSig {
    pub state: (u128, u64),
    pub log: (u128, u64),
    pub wires: Vec<(String, u128, u64)>,
}

#[derive(Debug, Clone)]
pub struct ParsedKimiSession {
    pub sig: KimiSessionSig,
    pub records: AgentRecords,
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

/// 日志不存在时没有延迟样本；其他读取错误返回 `None`
fn parse_kimi_log_latencies(log_path: &Path) -> Option<Vec<LogLatencySample>> {
    let Some(text) = read_text_if_exists(log_path)? else {
        return Some(Vec::new());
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
    Some(out)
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
        // 权限等读取错误不能当作文件不存在，否则会话会被移出缓存
        match fs::metadata(&wire) {
            Ok(m) if m.is_file() => {
                let name = entry.file_name().to_string_lossy().into_owned();
                wires.push((name, wire));
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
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

    // 任一文件读取出错时整个会话返回 None，由调用方保留上次的完整结果
    let state_val = read_text_if_exists(&session_dir.join("state.json"))?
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

    let mut log_samples = parse_kimi_log_latencies(&session_dir.join("logs/kimi-code.log"))?;

    let mut requests = Vec::new();
    let mut prompts = Vec::new();
    let mut tools = Vec::new();
    let mut events = Vec::new();
    let mut activities = Vec::new();
    let mut read_any = false;

    for (_, wire_path) in wires {
        // 列举后被删除的 wire 跳过
        let Some(content) = read_text_if_exists(wire_path)? else {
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
                    requests.push(AgentRequest {
                        requests: 1,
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
                        prompts.push(AgentPrompt {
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
                        tools.push(AgentToolCall {
                            session_id: id.clone(),
                            ts_ms,
                            name,
                        });
                        activities.push((ts_ms.div_euclid(1000), project.clone(), id.clone()));
                    } else if inner_type.contains("compact") && ts_ms > 0 {
                        events.push(AgentEvent {
                            ts_ms,
                            kind: AgentEventKind::Compaction,
                        });
                    }
                }
                "turn.step.interrupted" => {
                    if ts_ms > 0 {
                        let reason = v.get("reason").and_then(|x| x.as_str()).unwrap_or("error");
                        let kind = match reason {
                            "aborted" | "cancelled" | "interrupted" => AgentEventKind::Abort,
                            _ => AgentEventKind::Error,
                        };
                        events.push(AgentEvent { ts_ms, kind });
                    }
                }
                other if other.contains("compact") && ts_ms > 0 => {
                    events.push(AgentEvent {
                        ts_ms,
                        kind: AgentEventKind::Compaction,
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
            events,
            activities,
        },
    })
}

pub fn sync_and_aggregate(
    cache: &mut HashMap<PathBuf, ParsedKimiSession>,
    home: &Path,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<ThinkingAgentAggregate> {
    let sessions_root = home.join(".kimi-code/sessions");

    if home.as_os_str().is_empty() {
        let had_data = !cache.is_empty();
        cache.clear();
        if !force_reaggregate && !had_data {
            return None;
        }
        return Some(aggregate(cache, pricing, today));
    }

    let Some(current_dirs) = list_session_dirs(&sessions_root) else {
        // 目录列举出错时保留原有缓存，避免瞬态失败清空数据
        return force_reaggregate.then(|| aggregate(cache, pricing, today));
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
        if let Some(parsed) = parse_session_dir(&dir, &wires, sig, home, &mut proj_cache) {
            cache.insert(dir, parsed);
            changed = true;
        }
    }

    if !changed && !force_reaggregate {
        return None;
    }

    Some(aggregate(cache, pricing, today))
}

fn aggregate(
    cache: &HashMap<PathBuf, ParsedKimiSession>,
    pricing: &PricingTable,
    today: NaiveDate,
) -> ThinkingAgentAggregate {
    thinking_agent::aggregate(&SPEC, cache.values().map(|p| &p.records), pricing, today)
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
        let rec = &parsed.records;
        assert_eq!(rec.sessions.len(), 1);
        assert_eq!(rec.sessions[0].id, "session_test");
        assert_eq!(rec.sessions[0].project, "~/work/app");
        assert_eq!(rec.sessions[0].title, "检查图片输入");
        assert_eq!(rec.prompts.len(), 1);
        assert_eq!(rec.tools.len(), 1);
        assert_eq!(rec.events.len(), 1);
        assert_eq!(rec.requests.len(), 1);
        let a = &rec.requests[0];
        assert_eq!(a.model, "kimi-k3.1-pro");
        assert_eq!(a.thinking, "max");
        assert_eq!(a.e2e_ms, Some(5351));
        assert_eq!(a.ttft_ms, Some(4808));
        assert_eq!(a.decode_ms, Some(541));

        let mut cache = HashMap::new();
        cache.insert(dir.clone(), parsed);
        let agg = aggregate(
            &cache,
            &PricingTable::default_table(),
            NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(),
        );
        assert!(agg.unpriced.is_empty());
        assert_eq!(agg.summary.recent_events.len(), 1);
        assert_eq!(agg.detail.events.len(), 1);
        assert_eq!(agg.detail.events[0].3, 1);
        assert_eq!(agg.detail.tools[0].1, "读文件与搜索");

        let _ = fs::remove_dir_all(&dir);
    }
}
