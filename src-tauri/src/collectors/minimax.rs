use super::common::{
    file_meta_sig, open_sqlite_readonly, resolve_project_root, should_replace_db_cache,
    DbReadState, ReadonlyDb,
};
use super::thinking_agent::{
    self, AgentEvent, AgentEventKind, AgentPrompt, AgentRecords, AgentRequest, AgentSession,
    AgentToolCall, ThinkingAgentAggregate, ThinkingAgentSpec,
};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::NaiveDate;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

const SPEC: ThinkingAgentSpec = ThinkingAgentSpec {
    platform: "minimax",
    orphan_project: "独立对话",
    cost: request_cost,
    tool_category,
};

fn request_cost(pricing: &PricingTable, a: &AgentRequest) -> Option<CostBreakdown> {
    pricing.minimax_cost(
        &a.model,
        a.ts_ms,
        a.inp,
        a.cache_read,
        a.cache_write,
        a.output,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinimaxDbSig {
    pub db_mtime_ms: u128,
    pub db_size: u64,
    pub wal_mtime_ms: u128,
    pub wal_size: u64,
}

/// 会话元数据，解析阶段用于补齐消息缺失的模型与思考强度
struct RawMinimaxSession {
    id: String,
    project: String,
    title: String,
    start_ts_ms: i64,
    effective_model: String,
    thinking: String,
}

#[derive(Debug, Clone)]
pub struct ParsedMinimaxDb {
    pub sig: MinimaxDbSig,
    /// 数据来自降级读取，可能缺少 WAL 中的最新写入
    pub degraded: bool,
    /// 待重读：降级读取的结果，或因降级读取而保留的上一次完整结果；即使文件签名未变也需要重读
    pub stale: bool,
    pub records: AgentRecords,
}

impl DbReadState for ParsedMinimaxDb {
    fn degraded(&self) -> bool {
        self.degraded
    }

    fn mark_stale(&mut self) {
        self.stale = true;
    }
}

struct TokenUsageLedgerRow {
    model: String,
    ts_ms: i64,
    inp: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
}

fn normalize_minimax_model(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed.rsplit('/').next().unwrap_or(trimmed).trim();
    match stripped.to_lowercase().as_str() {
        "minimax-m4" => "MiniMax-M4".into(),
        "minimax-m3.1-flash" => "MiniMax-M3.1-Flash".into(),
        "minimax-m3" => "MiniMax-M3".into(),
        "minimax-m2.7" => "MiniMax-M2.7".into(),
        "minimax-m2.7-highspeed" => "MiniMax-M2.7-highspeed".into(),
        "minimax-m2.5" => "MiniMax-M2.5".into(),
        "minimax-m2.5-highspeed" => "MiniMax-M2.5-highspeed".into(),
        "" => "未知模型".into(),
        _ => stripped.to_string(),
    }
}

fn normalize_thinking(variant: Option<&str>, effort: Option<&str>) -> String {
    if let Some(v) = variant {
        if v.eq_ignore_ascii_case("none-thinking") || v.eq_ignore_ascii_case("disabled") {
            return "关闭".into();
        }
    }
    if let Some(eff) = effort.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = eff.to_lowercase();
        return match lower.as_str() {
            "none" | "off" | "disabled" => "关闭".into(),
            _ => lower,
        };
    }
    "未记录".into()
}

fn resolve_minimax_project(
    is_default_ws: i64,
    project_ws: Option<&str>,
    ws: Option<&str>,
    home: &Path,
    cache: &mut HashMap<String, String>,
) -> String {
    if is_default_ws != 0 {
        return "独立对话".into();
    }
    let dir = project_ws
        .filter(|s| !s.trim().is_empty())
        .or_else(|| ws.filter(|s| !s.trim().is_empty()))
        .unwrap_or("");
    if dir.is_empty() {
        return "独立对话".into();
    }
    let minimax_root = home.join(".minimax");
    if !home.as_os_str().is_empty() && Path::new(dir).starts_with(&minimax_root) {
        return "独立对话".into();
    }
    resolve_project_root(dir, home, cache)
}

fn tool_category(name: &str) -> &'static str {
    if name.starts_with("mcp_") || name.starts_with("mcp__") {
        return "MCP 工具";
    }
    match name.to_lowercase().as_str() {
        "bash" | "run_code" | "task_output" | "task_stop" => "命令行",
        "read" | "grep" | "glob" | "ls" | "tool_search" => "读文件与搜索",
        "edit" | "write" | "multiedit" => "改文件",
        "web_fetch" | "web_search" => "联网",
        "todowrite" | "skill" | "agent" | "self_reminder" | "task_query" => "代理与任务",
        _ => "其他",
    }
}

pub fn parse_db(db_path: &Path, sig: MinimaxDbSig, home: &Path) -> Option<ParsedMinimaxDb> {
    let ReadonlyDb { conn, degraded } =
        open_sqlite_readonly(db_path, "SELECT count(*) FROM local_runtime_sessions")?;

    let mut proj_cache: HashMap<String, String> = HashMap::new();
    let mut sessions: HashMap<String, RawMinimaxSession> = HashMap::new();

    if let Ok(mut stmt) = conn.prepare(
        "SELECT session_id, title, is_default_workspace, project_workspace_dir, workspace_dir, \
         created_at_ms, updated_at_ms, extra_data_json FROM local_runtime_sessions",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        }) {
            for (id, title, is_def, proj_ws, ws, created, updated, extra_s) in rows.flatten() {
                let extra: serde_json::Value = extra_s
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(serde_json::Value::Null);
                let effective_model = extra
                    .get("effectiveModel")
                    .and_then(|v| v.as_str())
                    .map(normalize_minimax_model)
                    .unwrap_or_else(|| "未知模型".into());
                let thinking = normalize_thinking(
                    extra.get("effectiveModelVariant").and_then(|v| v.as_str()),
                    extra
                        .get("effectiveModelThinking")
                        .and_then(|t| t.get("effort"))
                        .and_then(|v| v.as_str()),
                );
                let project = resolve_minimax_project(
                    is_def.unwrap_or(0),
                    proj_ws.as_deref(),
                    ws.as_deref(),
                    home,
                    &mut proj_cache,
                );
                sessions.insert(
                    id.clone(),
                    RawMinimaxSession {
                        id,
                        project,
                        title: title.unwrap_or_default(),
                        start_ts_ms: created.unwrap_or(updated),
                        effective_model,
                        thinking,
                    },
                );
            }
        }
    }

    // 先加载运行时 token 账本表，用于补齐模型名与捕获不产生 UI 消息行的后台调用
    let mut ledger_by_session: HashMap<String, VecDeque<TokenUsageLedgerRow>> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT session_id, model, ts, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens \
         FROM local_runtime_token_usage ORDER BY ts, id",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
            ))
        }) {
            for (sid, model, ts, inp, cr, cw, out) in rows.flatten() {
                let inp_u = inp.max(0) as u64;
                let cr_u = cr.max(0) as u64;
                let cw_u = cw.max(0) as u64;
                let out_u = out.max(0) as u64;
                if inp_u == 0 && cr_u == 0 && cw_u == 0 && out_u == 0 {
                    continue;
                }
                ledger_by_session
                    .entry(sid)
                    .or_default()
                    .push_back(TokenUsageLedgerRow {
                        model: normalize_minimax_model(model.as_deref().unwrap_or("")),
                        ts_ms: ts,
                        inp: inp_u,
                        cache_read: cr_u,
                        cache_write: cw_u,
                        output: out_u,
                    });
            }
        }
    }

    let mut requests = Vec::new();
    let mut prompts = Vec::new();
    let mut tools = Vec::new();
    let mut events = Vec::new();
    let mut activities = Vec::new();
    let mut seen_turn_outcomes: HashSet<String> = HashSet::new();

    if let Ok(mut stmt) = conn.prepare(
        "SELECT session_id, role, turn_id, created_at_ms, data_json \
         FROM local_runtime_message_rows ORDER BY created_at_ms, id",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        }) {
            for (sid, role_opt, turn_id, created_ms, data_s) in rows.flatten() {
                let Ok(d) = serde_json::from_str::<serde_json::Value>(&data_s) else {
                    continue;
                };
                let role = role_opt
                    .as_deref()
                    .or_else(|| d.get("role").and_then(|v| v.as_str()))
                    .unwrap_or("");
                let ts_ms = d
                    .get("timestamp")
                    .and_then(|v| v.as_i64())
                    .filter(|&v| v > 0)
                    .unwrap_or(created_ms);
                let (project, default_model, default_thinking) = sessions
                    .get(&sid)
                    .map(|s| {
                        (
                            s.project.clone(),
                            s.effective_model.clone(),
                            s.thinking.clone(),
                        )
                    })
                    .unwrap_or_else(|| ("独立对话".into(), "未知模型".into(), "未记录".into()));

                if role == "user" {
                    prompts.push(AgentPrompt {
                        session_id: sid.clone(),
                        ts_ms,
                        project: project.clone(),
                    });
                    activities.push((ts_ms.div_euclid(1000), project, sid));
                    continue;
                }
                if role != "assistant" {
                    continue;
                }

                // 上下文压缩检查点本身也会触发独立 LLM 摘要调用，未写入 local_runtime_token_usage
                if d.get("kind").and_then(|v| v.as_str()) == Some("compaction") {
                    events.push(AgentEvent {
                        ts_ms,
                        kind: AgentEventKind::Compaction,
                    });
                    if let Some(tu) = d
                        .get("metadata")
                        .and_then(|m| m.get("tokenUsage"))
                        .and_then(|v| v.as_object())
                    {
                        let inp = tu.get("inputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                        let cr = tu
                            .get("cacheReadTokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        let cw = tu
                            .get("cacheWriteTokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        let out = tu.get("outputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                        if inp > 0 || cr > 0 || cw > 0 || out > 0 {
                            let model = d
                                .get("metadata")
                                .and_then(|m| m.get("model"))
                                .and_then(|v| v.as_str())
                                .map(normalize_minimax_model)
                                .unwrap_or(default_model);
                            activities.push((ts_ms.div_euclid(1000), project.clone(), sid.clone()));
                            requests.push(AgentRequest {
                                requests: 1,
                                session_id: sid,
                                ts_ms,
                                project,
                                model,
                                thinking: default_thinking,
                                inp,
                                cache_read: cr,
                                cache_write: cw,
                                output: out,
                                e2e_ms: None,
                                decode_ms: None,
                                ttft_ms: None,
                            });
                        }
                    }
                    continue;
                }

                activities.push((ts_ms.div_euclid(1000), project.clone(), sid.clone()));

                if let Some(finish) = d.get("finish_reason").and_then(|v| v.as_str()) {
                    match finish {
                        "aborted" | "cancelled" => {
                            events.push(AgentEvent {
                                ts_ms,
                                kind: AgentEventKind::Abort,
                            });
                            if let Some(ref tid) = turn_id {
                                seen_turn_outcomes.insert(tid.clone());
                            }
                        }
                        "error" => {
                            events.push(AgentEvent {
                                ts_ms,
                                kind: AgentEventKind::Error,
                            });
                            if let Some(ref tid) = turn_id {
                                seen_turn_outcomes.insert(tid.clone());
                            }
                        }
                        _ => {}
                    }
                }

                if let Some(tcs) = d.get("tool_calls").and_then(|v| v.as_array()) {
                    for tc in tcs {
                        let name = tc
                            .get("tool_name")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("unknown")
                            .to_string();
                        tools.push(AgentToolCall {
                            session_id: sid.clone(),
                            ts_ms,
                            name,
                        });
                    }
                }

                let Some(u) = d.get("usage").and_then(|v| v.as_object()) else {
                    continue;
                };
                let inp = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                let cr = u.get("cache_read").and_then(|v| v.as_u64()).unwrap_or(0);
                let mut cw = u.get("cache_write").and_then(|v| v.as_u64()).unwrap_or(0);
                let out = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                if inp == 0 && cr == 0 && cw == 0 && out == 0 {
                    continue;
                }

                // 与运行时账本按同会话与 token 三元组配对，避免重复入账并补齐模型名
                let matched_ledger = ledger_by_session.get_mut(&sid).and_then(|queue| {
                    queue
                        .iter()
                        .position(|r| r.inp == inp && r.cache_read == cr && r.output == out)
                        .and_then(|pos| queue.remove(pos))
                });
                if cw == 0 {
                    if let Some(ref led) = matched_ledger {
                        cw = led.cache_write;
                    }
                }

                let model = matched_ledger
                    .map(|l| l.model)
                    .filter(|m| m != "未知模型")
                    .or_else(|| {
                        d.get("context_usage_telemetry")
                            .and_then(|t| t.get("model"))
                            .and_then(|v| v.as_str())
                            .map(normalize_minimax_model)
                    })
                    .unwrap_or(default_model);

                let e2e_ms = u.get("request_duration_ms").and_then(|v| v.as_u64());
                let decode_ms = u.get("decode_duration_ms").and_then(|v| v.as_u64());
                let ttft_ms = match (e2e_ms, decode_ms) {
                    (Some(req), Some(dec)) if req > dec => Some(req - dec),
                    _ => None,
                };

                requests.push(AgentRequest {
                    requests: 1,
                    session_id: sid,
                    ts_ms,
                    project,
                    model,
                    thinking: default_thinking,
                    inp,
                    cache_read: cr,
                    cache_write: cw,
                    output: out,
                    e2e_ms,
                    decode_ms,
                    ttft_ms,
                });
            }
        }
    }

    // 回收未在 message_rows 中出现但已计费的运行时调用（如后台子任务/定时会话）
    for (sid, queue) in ledger_by_session {
        let (project, default_thinking) = sessions
            .get(&sid)
            .map(|s| (s.project.clone(), s.thinking.clone()))
            .unwrap_or_else(|| ("独立对话".into(), "未记录".into()));
        for row in queue {
            activities.push((row.ts_ms.div_euclid(1000), project.clone(), sid.clone()));
            requests.push(AgentRequest {
                requests: 1,
                session_id: sid.clone(),
                ts_ms: row.ts_ms,
                project: project.clone(),
                model: row.model,
                thinking: default_thinking.clone(),
                inp: row.inp,
                cache_read: row.cache_read,
                cache_write: row.cache_write,
                output: row.output,
                e2e_ms: None,
                decode_ms: None,
                ttft_ms: None,
            });
        }
    }

    // 补充记录在回合入口即失败或中止、未落盘 assistant finish_reason 的回合事件
    if let Ok(mut stmt) = conn.prepare(
        "SELECT turn_id, status, COALESCE(completed_at_ms, accepted_at_ms) \
         FROM local_runtime_turn_ingress WHERE status IN ('failed', 'aborted')",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        }) {
            for (tid, status, ts_ms) in rows.flatten() {
                if seen_turn_outcomes.contains(&tid) {
                    continue;
                }
                events.push(AgentEvent {
                    ts_ms,
                    kind: if status == "aborted" {
                        AgentEventKind::Abort
                    } else {
                        AgentEventKind::Error
                    },
                });
            }
        }
    }

    Some(ParsedMinimaxDb {
        sig,
        degraded,
        stale: degraded,
        records: AgentRecords {
            sessions: sessions
                .into_values()
                .map(|s| AgentSession {
                    id: s.id,
                    project: s.project,
                    title: s.title,
                    start_ts_ms: s.start_ts_ms,
                })
                .collect(),
            requests,
            prompts,
            tools,
            events,
            activities,
        },
    })
}

pub fn sync_and_aggregate(
    cache: &mut Option<ParsedMinimaxDb>,
    home: &Path,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<ThinkingAgentAggregate> {
    let db_path = home.join(".minimax/v2/sqlite/runtime-state.sqlite");

    let exists = if home.as_os_str().is_empty() {
        Ok(false)
    } else {
        db_path.try_exists()
    };
    match exists {
        Ok(false) => {
            let was_some = cache.is_some();
            *cache = None;
            if !force_reaggregate && !was_some {
                return None;
            }
            return Some(aggregate(None, pricing, today));
        }
        Err(_) => {
            // 路径访问出错（如目录临时无权限）时保留旧缓存，避免瞬态失败清空数据
            if !force_reaggregate {
                return None;
            }
        }
        Ok(true) => {
            let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
            let (db_mtime_ms, db_size) = file_meta_sig(&db_path);
            let (wal_mtime_ms, wal_size) = file_meta_sig(&wal_path);
            let sig = MinimaxDbSig {
                db_mtime_ms,
                db_size,
                wal_mtime_ms,
                wal_size,
            };

            let changed = cache.as_ref().is_none_or(|c| c.sig != sig || c.stale);
            if !changed && !force_reaggregate {
                return None;
            }
            if changed {
                if let Some(parsed) = parse_db(&db_path, sig, home) {
                    if should_replace_db_cache(cache.as_mut(), &parsed) {
                        *cache = Some(parsed);
                    }
                } else if !force_reaggregate {
                    return None;
                }
            }
        }
    }

    Some(aggregate(cache.as_ref(), pricing, today))
}

fn aggregate(
    db: Option<&ParsedMinimaxDb>,
    pricing: &PricingTable,
    today: NaiveDate,
) -> ThinkingAgentAggregate {
    thinking_agent::aggregate(&SPEC, db.map(|d| &d.records), pricing, today)
}

/// MiniMax 本地数据库中采集器读取的表结构，供解析测试与引擎夹具测试建库
#[cfg(test)]
pub(crate) const FIXTURE_SCHEMA: &str = "CREATE TABLE local_runtime_sessions (
            session_id TEXT PRIMARY KEY,
            title TEXT,
            is_default_workspace INTEGER NOT NULL DEFAULT 0,
            project_workspace_dir TEXT,
            workspace_dir TEXT,
            created_at_ms INTEGER,
            updated_at_ms INTEGER NOT NULL,
            extra_data_json TEXT NOT NULL DEFAULT '{}'
        );
        CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            model TEXT,
            ts INTEGER NOT NULL,
            input_tokens INTEGER NOT NULL,
            output_tokens INTEGER NOT NULL,
            cache_read_tokens INTEGER NOT NULL,
            cache_write_tokens INTEGER NOT NULL
        );
        CREATE TABLE local_runtime_message_rows (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            role TEXT,
            turn_id TEXT,
            created_at_ms INTEGER NOT NULL,
            data_json TEXT NOT NULL
        );
        CREATE TABLE local_runtime_turn_ingress (
            turn_id TEXT PRIMARY KEY,
            status TEXT NOT NULL,
            accepted_at_ms INTEGER NOT NULL,
            completed_at_ms INTEGER
        );";

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::fs;

    #[test]
    fn verify_minimax_parse_db_returns_none_on_invalid_file() {
        let dir = std::env::temp_dir().join(format!("tokenbar_minimax_bad_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let bad_db = dir.join("corrupt.sqlite");
        fs::write(&bad_db, b"not a sqlite file").unwrap();

        let sig = MinimaxDbSig {
            db_mtime_ms: 1,
            db_size: 17,
            wal_mtime_ms: 0,
            wal_size: 0,
        };
        assert!(parse_db(&bad_db, sig, Path::new("/Users/alice")).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_minimax_parse_db_pairs_ledger_compaction_and_timing() {
        let dir = std::env::temp_dir().join(format!("tokenbar_minimax_ok_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let db_path = dir.join("runtime-state.sqlite");
        let _ = fs::remove_file(&db_path);

        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(FIXTURE_SCHEMA).unwrap();

        conn.execute(
            "INSERT INTO local_runtime_sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                "s1",
                "测试会话",
                1i64,
                "/Users/alice/.minimax/sessions/s1/workspace",
                "/Users/alice/.minimax/sessions/s1/workspace",
                1_796_538_533_000i64,
                1_796_538_600_000i64,
                r#"{"effectiveModel":"minimax/MiniMax-M4","effectiveModelVariant":"thinking","effectiveModelThinking":{"effort":"xhigh"}}"#
            ],
        )
        .unwrap();

        // 1 条正常请求（与 message_rows 匹配，不应重复计费） + 1 条后台调用（仅存在于 ledger）
        conn.execute(
            "INSERT INTO local_runtime_token_usage (session_id, model, ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params!["s1", "minimax/MiniMax-M4", 1_796_538_534_000i64, 1000i64, 500i64, 2000i64, 0i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_token_usage (session_id, model, ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params!["s1", "minimax/MiniMax-M3.1-Flash", 1_796_538_580_000i64, 200i64, 100i64, 0i64, 0i64],
        )
        .unwrap();

        // 1 条用户提问 + 1 条带耗时与工具的回复 + 1 条上下文压缩事件
        conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params!["s1", "user", "t1", 1_796_538_534_000i64, r#"{"role":"user","timestamp":1796538534000,"msg_content":"hello"}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "s1",
                "assistant",
                "t1",
                1_796_538_540_000i64,
                r#"{"role":"assistant","timestamp":1796538540000,"finish_reason":"toolUse","usage":{"input_tokens":1000,"cache_read":2000,"output_tokens":500,"request_duration_ms":6000,"decode_duration_ms":4800},"tool_calls":[{"tool_name":"edit"}]}"#
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "s1",
                "assistant",
                "t1",
                1_796_538_560_000i64,
                r#"{"role":"assistant","kind":"compaction","timestamp":1796538560000,"metadata":{"tokenUsage":{"inputTokens":300,"cacheReadTokens":700,"cacheWriteTokens":0,"outputTokens":100}}}"#
            ],
        )
        .unwrap();
        drop(conn);

        let sig = MinimaxDbSig {
            db_mtime_ms: 1,
            db_size: 100,
            wal_mtime_ms: 0,
            wal_size: 0,
        };
        let parsed = parse_db(&db_path, sig, Path::new("/Users/alice")).unwrap();
        let rec = &parsed.records;
        assert_eq!(rec.prompts.len(), 1);
        assert_eq!(rec.tools.len(), 1);
        assert_eq!(rec.events.len(), 1);
        // 1 normal + 1 compaction + 1 unmatched ledger = 3
        assert_eq!(rec.requests.len(), 3);
        assert_eq!(rec.requests[0].model, "MiniMax-M4");
        assert_eq!(rec.requests[0].e2e_ms, Some(6000));
        assert_eq!(rec.requests[0].decode_ms, Some(4800));
        assert_eq!(rec.requests[0].ttft_ms, Some(1200));
        assert_eq!(rec.requests[0].project, "独立对话");

        let agg = aggregate(
            Some(&parsed),
            &PricingTable::default_table(),
            NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(),
        );
        assert!(agg.unpriced.is_empty());
        assert_eq!(agg.events.len(), 3);
        assert_eq!(agg.detail.events.len(), 1);
        assert_eq!(agg.detail.events[0].1, 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
