use super::common::{
    build_ranked_index, compute_active_minutes, day_offset, fallback_session_title, file_meta_sig,
    find_first_day, open_sqlite_readonly, resolve_project_root, round1, round2, round4,
    should_replace_db_cache, top_key_stable, valid_agg_duration_ms, DbReadState, ReadonlyDb,
};
use super::UnifiedEvent;
use crate::models::{ZcodeDetail, ZcodeSessionRow, ZcodeUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{Local, NaiveDate, TimeZone, Timelike};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZcodeDbSig {
    pub db_mtime_ms: u128,
    pub db_size: u64,
    pub wal_mtime_ms: u128,
    pub wal_size: u64,
}

#[derive(Debug, Clone)]
pub struct RawZcodeSession {
    pub id: String,
    pub project: String,
    pub title: String,
    pub start_ts_ms: i64,
}

#[derive(Debug, Clone)]
pub struct RawZcodeAsst {
    pub session_id: String,
    pub ts_ms: i64,
    pub project: String,
    pub model: String,
    pub mode: String,
    pub raw_in: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
    pub e2e_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct RawZcodePrompt {
    pub session_id: String,
    pub ts_ms: i64,
    pub project: String,
}

#[derive(Debug, Clone)]
pub struct RawZcodeTool {
    pub session_id: String,
    pub ts_ms: i64,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct ParsedZcodeDb {
    pub sig: ZcodeDbSig,
    /// 数据来自降级读取，可能缺少 WAL 中的最新写入
    pub degraded: bool,
    /// 待重读：降级读取的结果，或因降级读取而保留的上一次完整结果；即使文件签名未变也需要重读
    pub stale: bool,
    pub sessions: HashMap<String, RawZcodeSession>,
    pub assistants: Vec<RawZcodeAsst>,
    pub prompts: Vec<RawZcodePrompt>,
    pub tools: Vec<RawZcodeTool>,
    pub activities: Vec<(i64, String, String)>,
}

impl DbReadState for ParsedZcodeDb {
    fn degraded(&self) -> bool {
        self.degraded
    }

    fn mark_stale(&mut self) {
        self.stale = true;
    }
}

pub struct ZcodeAggregateResult {
    pub events: Vec<UnifiedEvent>,
    pub detail: ZcodeDetail,
    pub unpriced: BTreeMap<String, u64>,
}

fn normalize_zcode_model(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    match lower.as_str() {
        "glm-5.3" => "GLM-5.3".into(),
        "glm-5.3-flash" => "GLM-5.3-Flash".into(),
        "glm-5.3-flashx" => "GLM-5.3-FlashX".into(),
        "glm-5.4" => "GLM-5.4".into(),
        "" => "未知模型".into(),
        _ => lower,
    }
}

fn tool_category(name: &str) -> &'static str {
    if name.starts_with("mcp__") {
        return "MCP 工具";
    }
    match name {
        "Bash" | "TaskOutput" | "TaskStop" => "命令行",
        "Read" | "Grep" | "Glob" | "LS" | "analyze_image" => "读文件与搜索",
        "Edit" | "Write" | "MultiEdit" => "改文件",
        "WebFetch" | "WebSearch" => "联网",
        "Agent" | "Skill" | "TodoWrite" => "代理与任务",
        _ => "其他",
    }
}

fn parse_db(db_path: &Path, sig: ZcodeDbSig, home: &Path) -> Option<ParsedZcodeDb> {
    let ReadonlyDb { conn, degraded } =
        open_sqlite_readonly(db_path, "SELECT count(*) FROM session")?;

    let mut proj_cache: HashMap<String, String> = HashMap::new();
    let mut sessions: HashMap<String, RawZcodeSession> = HashMap::new();

    if let Ok(mut stmt) = conn.prepare("SELECT id, directory, title, time_created FROM session") {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
            ))
        }) {
            for (id, dir, title, tc) in rows.flatten() {
                let project =
                    resolve_project_root(dir.as_deref().unwrap_or(""), home, &mut proj_cache);
                sessions.insert(
                    id.clone(),
                    RawZcodeSession {
                        id,
                        project,
                        title: title.unwrap_or_default(),
                        start_ts_ms: tc,
                    },
                );
            }
        }
    }

    // 先扫 part 表：收集工具调用并定位每条 assistant 消息剥离工具执行后的模型生成结束时刻
    let mut tools = Vec::new();
    let mut msg_gen_end: HashMap<String, i64> = HashMap::new();
    if let Ok(mut stmt) =
        conn.prepare("SELECT message_id, session_id, time_created, time_updated, data FROM part")
    {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        }) {
            for (mid, sid, ptc, ptu, data_s) in rows.flatten() {
                let Ok(d) = serde_json::from_str::<serde_json::Value>(&data_s) else {
                    continue;
                };
                match d.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "reasoning" | "text" => {
                        let end_ts = d
                            .get("time")
                            .and_then(|t| t.get("end"))
                            .and_then(|v| v.as_i64())
                            .unwrap_or(ptu);
                        msg_gen_end
                            .entry(mid)
                            .and_modify(|cur| {
                                if end_ts > *cur {
                                    *cur = end_ts;
                                }
                            })
                            .or_insert(end_ts);
                    }
                    "tool" => {
                        // tool part 的 time_created 为模型生成工具调用完成的时刻，早于本地工具执行
                        msg_gen_end
                            .entry(mid)
                            .and_modify(|cur| {
                                if ptc > *cur {
                                    *cur = ptc;
                                }
                            })
                            .or_insert(ptc);
                        let name = d
                            .get("tool")
                            .or_else(|| d.get("name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown")
                            .to_string();
                        tools.push(RawZcodeTool {
                            session_id: sid,
                            ts_ms: ptc,
                            name,
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    let mut assistants = Vec::new();
    let mut prompts = Vec::new();
    let mut activities = Vec::new();

    if let Ok(mut stmt) =
        conn.prepare("SELECT id, session_id, time_created, data FROM message ORDER BY time_created")
    {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        }) {
            for (mid, sid, tc, data_s) in rows.flatten() {
                let Ok(d) = serde_json::from_str::<serde_json::Value>(&data_s) else {
                    continue;
                };
                let role = d.get("role").and_then(|v| v.as_str()).unwrap_or("");
                let cwd = d
                    .get("path")
                    .and_then(|p| p.get("cwd").or_else(|| p.get("root")))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let project = if !cwd.is_empty() {
                    resolve_project_root(cwd, home, &mut proj_cache)
                } else {
                    sessions
                        .get(&sid)
                        .map(|s| s.project.clone())
                        .unwrap_or_else(|| "未记录项目".into())
                };
                let t_created = d
                    .get("time")
                    .and_then(|t| t.get("created"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(tc);
                let t_completed = d
                    .get("time")
                    .and_then(|t| t.get("completed"))
                    .and_then(|v| v.as_i64());
                let ts_ms = t_completed.unwrap_or(t_created);

                if role == "user" {
                    let origin = d
                        .get("semantics")
                        .and_then(|s| s.get("origin"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("real_user");
                    if origin == "real_user" {
                        prompts.push(RawZcodePrompt {
                            session_id: sid.clone(),
                            ts_ms,
                            project: project.clone(),
                        });
                        activities.push((ts_ms.div_euclid(1000), project, sid));
                    }
                } else if role == "assistant" {
                    activities.push((ts_ms.div_euclid(1000), project.clone(), sid.clone()));
                    let Some(tok) = d.get("tokens").and_then(|v| v.as_object()) else {
                        continue;
                    };
                    let total = tok.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
                    let raw_in = tok.get("input").and_then(|v| v.as_u64()).unwrap_or(0);
                    let output = tok.get("output").and_then(|v| v.as_u64()).unwrap_or(0);
                    let cache_obj = tok.get("cache").and_then(|v| v.as_object());
                    let cache_read = cache_obj
                        .and_then(|c| c.get("read"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let cache_write = cache_obj
                        .and_then(|c| c.get("write"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    if total == 0
                        && raw_in == 0
                        && output == 0
                        && cache_read == 0
                        && cache_write == 0
                    {
                        continue;
                    }
                    let reasoning = tok.get("reasoning").and_then(|v| v.as_u64()).unwrap_or(0);

                    let raw_model = d
                        .get("modelId")
                        .or_else(|| d.get("modelID"))
                        .or_else(|| {
                            d.get("model")
                                .and_then(|m| m.get("modelId").or_else(|| m.get("modelID")))
                        })
                        .and_then(|v| v.as_str())
                        .unwrap_or("未知模型");
                    let model = normalize_zcode_model(raw_model);
                    let mode = d
                        .get("mode")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("default")
                        .to_string();

                    let llm_end = msg_gen_end
                        .get(&mid)
                        .copied()
                        .map(|ge| t_completed.map_or(ge, |tc_end| ge.min(tc_end)))
                        .or(t_completed);
                    let e2e_ms = llm_end
                        .filter(|&end| end > t_created)
                        .map(|end| (end - t_created) as u64);

                    assistants.push(RawZcodeAsst {
                        session_id: sid,
                        ts_ms,
                        project,
                        model,
                        mode,
                        raw_in,
                        cache_read,
                        cache_write,
                        output,
                        reasoning,
                        e2e_ms,
                    });
                }
            }
        }
    }

    Some(ParsedZcodeDb {
        sig,
        degraded,
        stale: degraded,
        sessions,
        assistants,
        prompts,
        tools,
        activities,
    })
}

pub fn sync_and_aggregate(
    cache: &mut Option<ParsedZcodeDb>,
    home: &Path,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<ZcodeAggregateResult> {
    let db_path = home.join(".zcode/cli/db/db.sqlite");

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
            return Some(empty_result(today));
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
            let sig = ZcodeDbSig {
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
                // 瞬态读取失败（如 SQLite checkpoint 写锁）时保留旧缓存，避免界面数据闪空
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

    let Some(db) = cache.as_ref() else {
        return Some(empty_result(today));
    };

    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut unified_events: Vec<UnifiedEvent> = Vec::new();
    #[derive(Default)]
    struct ZcodeUsageBucket {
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
    let mut usage_map: HashMap<(String, u32, String, String, String), ZcodeUsageBucket> =
        HashMap::new();
    let mut prompts_map: HashMap<(String, u32, String), u64> = HashMap::new();
    let mut tools_map: HashMap<(String, String, String), u64> = HashMap::new();
    let mut session_days: HashSet<(String, String)> = HashSet::new();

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
    }

    let mut sessions: HashMap<String, SessAcc> = db
        .sessions
        .iter()
        .map(|(id, s)| {
            (
                id.clone(),
                SessAcc {
                    id: id.clone(),
                    project: s.project.clone(),
                    title: s.title.clone(),
                    start_ts: s.start_ts_ms.div_euclid(1000),
                    prompts: 0,
                    reqs: 0,
                    tools: 0,
                    inp: 0,
                    cr: 0,
                    cw: 0,
                    out: 0,
                    cost: 0.0,
                    models: HashMap::new(),
                },
            )
        })
        .collect();

    for p in &db.prompts {
        let Some(dt) = Local.timestamp_millis_opt(p.ts_ms).single() else {
            continue;
        };
        let day_str = dt.format("%Y-%m-%d").to_string();
        *prompts_map
            .entry((day_str.clone(), dt.hour(), p.project.clone()))
            .or_insert(0) += 1;
        session_days.insert((day_str, p.session_id.clone()));
        if let Some(s) = sessions.get_mut(&p.session_id) {
            s.prompts += 1;
        }
    }

    for t in &db.tools {
        let Some(dt) = Local.timestamp_millis_opt(t.ts_ms).single() else {
            continue;
        };
        let day_str = dt.format("%Y-%m-%d").to_string();
        let proj = sessions
            .get(&t.session_id)
            .map(|s| s.project.clone())
            .unwrap_or_else(|| "未记录项目".into());
        *tools_map
            .entry((day_str, proj, t.name.clone()))
            .or_insert(0) += 1;
        if let Some(s) = sessions.get_mut(&t.session_id) {
            s.tools += 1;
        }
    }

    for a in &db.assistants {
        let Some(dt) = Local.timestamp_millis_opt(a.ts_ms).single() else {
            continue;
        };
        let day_str = dt.format("%Y-%m-%d").to_string();
        session_days.insert((day_str.clone(), a.session_id.clone()));

        // Zcode 的 tokens.input 包含 cache.read 和 cache.write
        let inp = a
            .raw_in
            .saturating_sub(a.cache_read.saturating_add(a.cache_write));
        let cb = match pricing.zcode_cost(
            &a.model,
            a.ts_ms,
            a.raw_in,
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
                a.mode.clone(),
            ))
            .or_default();
        b.n += 1;
        b.inp += inp;
        b.cr += a.cache_read;
        b.cw += a.cache_write;
        b.out += a.output;
        b.reason += a.reasoning;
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

        let title = if let Some(s) = sessions.get_mut(&a.session_id) {
            s.reqs += 1;
            s.inp += inp;
            s.cr += a.cache_read;
            s.cw += a.cache_write;
            s.out += a.output;
            s.cost += cost;
            *s.models.entry(a.model.clone()).or_insert(0) += 1;
            fallback_session_title(&s.title, &s.id)
        } else {
            fallback_session_title("", &a.session_id)
        };

        unified_events.push(UnifiedEvent {
            platform: "zcode",
            requests: 1,
            session: a.session_id.clone(),
            project: a.project.clone(),
            session_title: title,
            ts_ms: a.ts_ms,
            date: day_str,
            model: a.model.clone(),
            effort: a.mode.clone(),
            input: inp,
            cache_read: a.cache_read,
            cache_write: a.cache_write,
            output: a.output,
            cost,
            ci: cb.c_in,
            ccr: cb.c_cr,
            ccw: cb.c_cw,
            co: cb.c_out,
            e2e_ms: a.e2e_ms,
            decode_ms: None,
            ttft_ms: None,
        });
    }

    let mut activity = db.activities.clone();
    let active_stats = compute_active_minutes(&mut activity);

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
            .chain(tools_map.keys().map(|k| k.0.as_str())),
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

    let mut mode_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, _, _, mode), b) in &usage_map {
        *mode_score.entry(mode.clone()).or_insert(0) += b.n;
    }
    let (modes, mode_i) = build_ranked_index(mode_score);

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
        .map(|((d, hr, proj, m, mode), b)| {
            ZcodeUsageRow(
                day_offset(first_day, &d),
                hr,
                proj_i[&proj],
                model_i[&m],
                mode_i[&mode],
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
            let title = fallback_session_title(&s.title, &s.id);
            ZcodeSessionRow {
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
                id: s.id,
                title,
            }
        })
        .collect();

    Some(ZcodeAggregateResult {
        events: unified_events,
        detail: ZcodeDetail {
            first_day: first_day.format("%Y-%m-%d").to_string(),
            today: today.format("%Y-%m-%d").to_string(),
            day_count: (today - first_day).num_days() + 1,
            projects,
            models,
            modes,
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
            session_days: session_day_rows,
            sessions: session_rows,
        },
        unpriced,
    })
}

fn empty_result(today: NaiveDate) -> ZcodeAggregateResult {
    let ts = today.format("%Y-%m-%d").to_string();
    ZcodeAggregateResult {
        events: Vec::new(),
        detail: ZcodeDetail {
            first_day: ts.clone(),
            today: ts,
            day_count: 1,
            projects: Vec::new(),
            models: Vec::new(),
            modes: Vec::new(),
            tools: Vec::new(),
            usage: Vec::new(),
            prompts: Vec::new(),
            active: Vec::new(),
            tool_calls: Vec::new(),
            session_days: Vec::new(),
            sessions: Vec::new(),
        },
        unpriced: BTreeMap::new(),
    }
}

/// Zcode 本地数据库中采集器读取的表结构，供解析测试与引擎夹具测试建库
#[cfg(test)]
pub(crate) const FIXTURE_SCHEMA: &str = "CREATE TABLE session (
        id TEXT PRIMARY KEY,
        directory TEXT,
        title TEXT,
        time_created INTEGER NOT NULL
    );
    CREATE TABLE message (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL,
        time_created INTEGER NOT NULL,
        data TEXT NOT NULL
    );
    CREATE TABLE part (
        id TEXT PRIMARY KEY,
        message_id TEXT NOT NULL,
        session_id TEXT NOT NULL,
        time_created INTEGER NOT NULL,
        time_updated INTEGER NOT NULL,
        data TEXT NOT NULL
    );";

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};
    use std::fs;

    #[test]
    fn verify_zcode_parse_db_returns_none_on_invalid_file() {
        let dir = std::env::temp_dir().join(format!("tokenbar_zcode_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let bad_db = dir.join("corrupt.sqlite");
        fs::write(&bad_db, b"not a sqlite file").unwrap();

        let sig = ZcodeDbSig {
            db_mtime_ms: 1,
            db_size: 17,
            wal_mtime_ms: 0,
            wal_size: 0,
        };
        assert!(parse_db(&bad_db, sig, Path::new("/Users/alice")).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_zcode_parse_db_strips_tool_execution_and_filters_prompts() {
        let dir = std::env::temp_dir().join(format!("tokenbar_zcode_ok_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("db.sqlite");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(FIXTURE_SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO session VALUES ('s1', '/Users/alice/work/app', '整理配置', 1000)",
            [],
        )
        .unwrap();
        let messages = [
            ("m1", 1_000, r#"{"role":"user","time":{"created":1000}}"#),
            // 系统自动注入的提问不计入用户提问
            (
                "m2",
                1_500,
                r#"{"role":"user","semantics":{"origin":"system"},"time":{"created":1500}}"#,
            ),
            (
                "m3",
                2_000,
                r#"{"role":"assistant","modelID":"GLM-5.3","tokens":{"total":3400,"input":3000,"output":400,"cache":{"read":2000,"write":0}},"time":{"created":2000,"completed":20000}}"#,
            ),
            // Token 全为 0 的回复只记活跃，不计请求
            (
                "m4",
                30_000,
                r#"{"role":"assistant","tokens":{"total":0,"input":0,"output":0},"time":{"created":30000}}"#,
            ),
        ];
        for (id, tc, data) in messages {
            conn.execute(
                "INSERT INTO message VALUES (?1, 's1', ?2, ?3)",
                params![id, tc, data],
            )
            .unwrap();
        }
        // 文本生成于 7000 结束，工具调用于 9000 生成；之后到 20000 的时间为本地工具执行，不计入端到端耗时
        conn.execute(
            "INSERT INTO part VALUES ('p1', 'm3', 's1', 3000, 7000, ?1)",
            [r#"{"type":"text","time":{"end":7000}}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p2', 'm3', 's1', 9000, 19000, ?1)",
            [r#"{"type":"tool","tool":"Read"}"#],
        )
        .unwrap();
        drop(conn);

        let sig = ZcodeDbSig {
            db_mtime_ms: 1,
            db_size: 1,
            wal_mtime_ms: 0,
            wal_size: 0,
        };
        let parsed = parse_db(&db_path, sig, Path::new("/Users/alice")).unwrap();
        assert!(!parsed.degraded && !parsed.stale);
        assert_eq!(parsed.sessions["s1"].project, "~/work/app");
        assert_eq!(parsed.prompts.len(), 1);
        assert_eq!(parsed.tools.len(), 1);
        assert_eq!(parsed.tools[0].name, "Read");
        assert_eq!(parsed.activities.len(), 3);
        assert_eq!(parsed.assistants.len(), 1);
        let a = &parsed.assistants[0];
        assert_eq!(a.model, "GLM-5.3");
        assert_eq!(a.mode, "default");
        assert_eq!(a.project, "~/work/app");
        assert_eq!((a.raw_in, a.cache_read, a.output), (3000, 2000, 400));
        assert_eq!(a.ts_ms, 20_000);
        assert_eq!(a.e2e_ms, Some(7_000));

        let _ = fs::remove_dir_all(&dir);
    }
}
