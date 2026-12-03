use crate::models::{ZcodeDetail, ZcodeSessionRow, ZcodeUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{Connection, OpenFlags};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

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
    pub sessions: HashMap<String, RawZcodeSession>,
    pub assistants: Vec<RawZcodeAsst>,
    pub prompts: Vec<RawZcodePrompt>,
    pub tools: Vec<RawZcodeTool>,
    pub activities: Vec<(i64, String, String)>,
}

#[derive(Debug, Clone)]
pub struct UnifiedZcodeEvent {
    pub session: String,
    pub project: String,
    pub session_title: String,
    pub ts_ms: i64,
    pub date: String,
    pub model: String,
    pub mode: String,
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

pub struct ZcodeAggregateResult {
    pub events: Vec<UnifiedZcodeEvent>,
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

fn file_meta_sig(path: &Path) -> (u128, u64) {
    match fs::metadata(path) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            (mtime, m.len())
        }
        Err(_) => (0, 0),
    }
}

fn project_of(
    cwd: &str,
    home: &Path,
    home_str: &str,
    cache: &mut HashMap<String, String>,
) -> String {
    if cwd.is_empty() {
        return "未记录项目".into();
    }
    if let Some(hit) = cache.get(cwd) {
        return hit.clone();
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
    let display = if !home_str.is_empty() && resolved.starts_with(home_str) {
        format!("~{}", &resolved[home_str.len()..])
    } else {
        resolved
    };
    cache.insert(cwd.to_string(), display.clone());
    display
}

fn parse_db(db_path: &Path, sig: ZcodeDbSig, home: &Path, home_str: &str) -> Option<ParsedZcodeDb> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
    .and_then(|c| {
        let _ = c.busy_timeout(Duration::from_millis(500));
        if c.query_row("SELECT count(*) FROM session", [], |r| r.get::<_, i64>(0))
            .is_ok()
        {
            Some(c)
        } else {
            None
        }
    })
    .or_else(|| {
        let uri = format!("file:{}?mode=ro&immutable=1", db_path.display());
        Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()
    })?;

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
                let project = project_of(
                    dir.as_deref().unwrap_or(""),
                    home,
                    home_str,
                    &mut proj_cache,
                );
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

    let mut assistants = Vec::new();
    let mut prompts = Vec::new();
    let mut activities = Vec::new();

    if let Ok(mut stmt) =
        conn.prepare("SELECT session_id, time_created, data FROM message ORDER BY time_created")
    {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        }) {
            for (sid, tc, data_s) in rows.flatten() {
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
                    project_of(cwd, home, home_str, &mut proj_cache)
                } else {
                    sessions
                        .get(&sid)
                        .map(|s| s.project.clone())
                        .unwrap_or_else(|| "未记录项目".into())
                };
                let ts_ms = d
                    .get("time")
                    .and_then(|t| t.get("completed").or_else(|| t.get("created")))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(tc);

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
                    });
                }
            }
        }
    }

    let mut tools = Vec::new();
    if let Ok(mut stmt) = conn.prepare("SELECT session_id, time_created, data FROM part") {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        }) {
            for (sid, tc, data_s) in rows.flatten() {
                if !data_s.contains("\"tool\"") {
                    continue;
                }
                let Ok(d) = serde_json::from_str::<serde_json::Value>(&data_s) else {
                    continue;
                };
                if d.get("type").and_then(|v| v.as_str()) == Some("tool") {
                    let name = d
                        .get("tool")
                        .or_else(|| d.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_string();
                    tools.push(RawZcodeTool {
                        session_id: sid,
                        ts_ms: tc,
                        name,
                    });
                }
            }
        }
    }

    Some(ParsedZcodeDb {
        sig,
        sessions,
        assistants,
        prompts,
        tools,
        activities,
    })
}

pub fn sync_and_aggregate(
    cache: &mut Option<ParsedZcodeDb>,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<ZcodeAggregateResult> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let home_str = home.to_string_lossy().to_string();
    let db_path = home.join(".zcode/cli/db/db.sqlite");

    if !db_path.exists() {
        let was_some = cache.is_some();
        *cache = None;
        if !force_reaggregate && !was_some {
            return None;
        }
        return Some(empty_result(today));
    }

    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let (db_mtime_ms, db_size) = file_meta_sig(&db_path);
    let (wal_mtime_ms, wal_size) = file_meta_sig(&wal_path);
    let sig = ZcodeDbSig {
        db_mtime_ms,
        db_size,
        wal_mtime_ms,
        wal_size,
    };

    let changed = cache.as_ref().is_none_or(|c| c.sig != sig);
    if !changed && !force_reaggregate {
        return None;
    }
    if changed {
        *cache = parse_db(&db_path, sig, &home, &home_str);
    }

    let Some(db) = cache.as_ref() else {
        return Some(empty_result(today));
    };

    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut unified_events: Vec<UnifiedZcodeEvent> = Vec::new();
    // usage[(day, hr, proj, model, mode)] = (n, in, cr, cw, out, reason, cost, ci, ccr, ccw, co, cache_saved)
    #[allow(clippy::type_complexity)]
    let mut usage_map: HashMap<
        (String, u32, String, String, String),
        (u64, u64, u64, u64, u64, u64, f64, f64, f64, f64, f64, f64),
    > = HashMap::new();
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
        reason: u64,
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
                    reason: 0,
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
            .or_insert((0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0));
        b.0 += 1;
        b.1 += inp;
        b.2 += a.cache_read;
        b.3 += a.cache_write;
        b.4 += a.output;
        b.5 += a.reasoning;
        b.6 += cost;
        b.7 += cb.c_in;
        b.8 += cb.c_cr;
        b.9 += cb.c_cw;
        b.10 += cb.c_out;
        b.11 += cb.cache_saved;

        let title = if let Some(s) = sessions.get_mut(&a.session_id) {
            s.reqs += 1;
            s.inp += inp;
            s.cr += a.cache_read;
            s.cw += a.cache_write;
            s.out += a.output;
            s.reason += a.reasoning;
            s.cost += cost;
            *s.models.entry(a.model.clone()).or_insert(0) += 1;
            if s.title.is_empty() {
                s.id.chars().take(12).collect()
            } else {
                s.title.clone()
            }
        } else {
            a.session_id.chars().take(12).collect()
        };

        unified_events.push(UnifiedZcodeEvent {
            session: a.session_id.clone(),
            project: a.project.clone(),
            session_title: title,
            ts_ms: a.ts_ms,
            date: day_str,
            model: a.model.clone(),
            mode: a.mode.clone(),
            input: inp,
            cache_read: a.cache_read,
            cache_write: a.cache_write,
            output: a.output,
            cost,
            ci: cb.c_in,
            ccr: cb.c_cr,
            ccw: cb.c_cw,
            co: cb.c_out,
        });
    }

    let mut activity = db.activities.clone();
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

    let mut valid_sessions: Vec<SessAcc> = sessions
        .into_values()
        .filter(|s| s.reqs > 0 || s.prompts > 0)
        .collect();
    valid_sessions.sort_by_key(|s| s.start_ts);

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
    for s in &valid_sessions {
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

    let mut mode_score: HashMap<String, u64> = HashMap::new();
    for ((_, _, _, _, mode), b) in &usage_map {
        *mode_score.entry(mode.clone()).or_insert(0) += b.0;
    }
    let mut modes: Vec<String> = mode_score.keys().cloned().collect();
    modes.sort_by(|a, b| mode_score[b].cmp(&mode_score[a]).then_with(|| a.cmp(b)));
    let mode_i: HashMap<String, usize> = modes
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

    let sess_i: HashMap<String, usize> = valid_sessions
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();

    let usage_rows = usage_map
        .into_iter()
        .map(|((d, hr, proj, m, mode), b)| {
            ZcodeUsageRow(
                day_idx(&d),
                hr,
                proj_i[&proj],
                model_i[&m],
                mode_i[&mode],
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
                round4(b.11),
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

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, sid)| Some((day_idx(&d), *sess_i.get(&sid)?)))
        .collect();

    let session_rows = valid_sessions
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
            ZcodeSessionRow {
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
                reason: s.reason,
                cost: round4(s.cost),
                top_model_idx: top_model,
                title: if s.title.is_empty() {
                    s.id.chars().take(12).collect()
                } else {
                    s.title
                },
            }
        })
        .collect();

    Some(ZcodeAggregateResult {
        events: unified_events,
        detail: ZcodeDetail {
            first_day: first_day.format("%Y-%m-%d").to_string(),
            today: today.format("%Y-%m-%d").to_string(),
            day_count: (today - first_day).num_days() + 1,
            idle_gap_minutes: 10,
            unpriced: unpriced.clone(),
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
            idle_gap_minutes: 10,
            unpriced: BTreeMap::new(),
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

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}
