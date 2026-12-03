use crate::models::{AgSessionRow, AgUsageRow, AntigravityDetail};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

pub const THINKING_ORDER: [&str; 5] = ["Low", "Medium", "High", "XHigh", "未记录"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgFileSig {
    pub db_mtime_ms: u128,
    pub db_size: u64,
    pub wal_mtime_ms: u128,
    pub wal_size: u64,
    pub tx_mtime_ms: u128,
    pub tx_size: u64,
}

#[derive(Debug, Clone)]
pub struct RawAgGen {
    pub mid: Option<String>,
    pub ts_sec: Option<i64>,
    pub model: String,
    pub thinking: String,
    pub input: u64,
    pub cache_read: u64,
    pub output: u64,
}

#[derive(Debug, Clone)]
pub struct RawAgTranscriptItem {
    pub ts_sec: Option<i64>,
    pub is_user_prompt: bool,
    pub prompt_text: Option<String>,
    pub is_error: bool,
    pub is_checkpoint: bool,
    pub tool_names: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedAgConv {
    pub sig: AgFileSig,
    pub cid: String,
    pub project: String,
    pub skipped_zero: u64,
    pub gens: Vec<RawAgGen>,
    pub transcript: Vec<RawAgTranscriptItem>,
}

#[derive(Debug, Clone)]
pub struct UnifiedAgEvent {
    pub session: String,
    pub project: String,
    pub session_title: String,
    pub ts_ms: i64,
    pub date: String,
    pub model: String,
    pub thinking: String,
    pub input: u64,
    pub cache_read: u64,
    pub output: u64,
    pub cost: f64,
    pub ci: f64,
    pub ccr: f64,
    pub co: f64,
}

pub struct AgAggregateResult {
    pub events: Vec<UnifiedAgEvent>,
    pub detail: AntigravityDetail,
    pub skipped_zero: u64,
    pub unpriced: BTreeMap<String, u64>,
}

enum ProtoVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn read_varint(data: &[u8], mut pos: usize) -> Option<(u64, usize)> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    while pos < data.len() && shift < 70 {
        let b = data[pos];
        pos += 1;
        val |= ((b & 0x7F) as u64) << shift;
        if b < 0x80 {
            return Some((val, pos));
        }
        shift += 7;
    }
    None
}

fn parse_proto_fields<'a>(data: &'a [u8]) -> HashMap<u32, ProtoVal<'a>> {
    let mut fields = HashMap::new();
    let mut pos = 0;
    let n = data.len();
    while pos < n {
        let Some((tag, next_pos)) = read_varint(data, pos) else {
            break;
        };
        pos = next_pos;
        let field_num = (tag >> 3) as u32;
        let wire = tag & 7;
        match wire {
            0 => {
                let Some((v, np)) = read_varint(data, pos) else {
                    break;
                };
                pos = np;
                fields.insert(field_num, ProtoVal::Varint(v));
            }
            2 => {
                let Some((len, np)) = read_varint(data, pos) else {
                    break;
                };
                pos = np;
                let end = pos.saturating_add(len as usize);
                if end > n {
                    break;
                }
                fields.insert(field_num, ProtoVal::Bytes(&data[pos..end]));
                pos = end;
            }
            1 => {
                let end = pos.saturating_add(8);
                if end > n {
                    break;
                }
                fields.insert(field_num, ProtoVal::Bytes(&data[pos..end]));
                pos = end;
            }
            5 => {
                let end = pos.saturating_add(4);
                if end > n {
                    break;
                }
                fields.insert(field_num, ProtoVal::Bytes(&data[pos..end]));
                pos = end;
            }
            _ => break,
        }
    }
    fields
}

fn split_model_thinking(raw_name: &str) -> (String, String) {
    let raw = raw_name.trim();
    let mut thinking = "未记录".to_string();
    let mut model = if raw.is_empty() {
        "未知模型".to_string()
    } else {
        raw.to_string()
    };
    if let (Some(idx), true) = (raw.rfind('('), raw.ends_with(')')) {
        let left = raw[..idx].trim();
        let cand = raw[idx + 1..raw.len() - 1].trim();
        model = left.to_string();
        if THINKING_ORDER.contains(&cand) {
            thinking = cand.to_string();
        }
    } else if let Some(idx) = raw.find('(') {
        model = raw[..idx].trim().to_string();
    }
    if model.contains("Hydrogen") {
        model = "Gemini 4 Hydrogen".into();
    } else if model.contains("Neon") {
        model = "Gemini 4 Neon".into();
    } else if model.contains("Carbon") {
        model = "Gemini 4 Carbon".into();
    }
    (model, thinking)
}

fn tool_category(name: &str) -> &'static str {
    match name {
        "read_file" | "list_dir" | "find_by_name" | "grep_search" | "view_file" => "读文件",
        "edit_file" | "write_file" | "multi_replace_file_content" | "replace_file_content" => {
            "改与写文件"
        }
        "run_command" | "manage_task" => "命令行",
        "search_web" | "webview_browser" | "read_url_content" => "联网与浏览",
        "ask_question" | "invoke_subagent" | "send_message" | "manage_subagents" | "swarm" => {
            "交互与代理"
        }
        "schedule" | "run_workflow" => "定时与工作流",
        _ => "其他",
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{:02x}", b);
    }
    s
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

fn extract_workspace(conn: &Connection, home_str: &str) -> String {
    let blob: Option<Vec<u8>> = conn
        .query_row(
            "SELECT data FROM trajectory_metadata_blob LIMIT 1",
            [],
            |row| row.get(0),
        )
        .ok();
    let Some(bytes) = blob else {
        return "独立对话".into();
    };
    let fields = parse_proto_fields(&bytes);
    let mut raw = String::new();
    if let Some(ProtoVal::Bytes(b)) = fields.get(&7) {
        raw = String::from_utf8_lossy(b).trim().to_string();
    } else if let Some(ProtoVal::Bytes(b)) = fields.get(&1) {
        let s = String::from_utf8_lossy(b);
        if let Some((_, rest)) = s.split_once("file://") {
            let clean = rest
                .split('\x12')
                .next()
                .unwrap_or("")
                .split('\n')
                .next()
                .unwrap_or("")
                .trim();
            raw = format!("file://{}", clean);
        }
    }
    if raw.is_empty() || raw == "outside-of-project" {
        return "独立对话".into();
    }
    let stripped = raw.strip_prefix("file://").unwrap_or(&raw);
    if !home_str.is_empty() && stripped.starts_with(home_str) {
        format!("~{}", &stripped[home_str.len()..])
    } else {
        stripped.to_string()
    }
}

fn clean_prompt_text(content: &str) -> String {
    if content.is_empty() {
        return String::new();
    }
    let inner = if let Some(start) = content.find("<USER_REQUEST>") {
        let after = &content[start + "<USER_REQUEST>".len()..];
        if let Some(end) = after.find("</USER_REQUEST>") {
            &after[..end]
        } else {
            after
        }
    } else {
        content
    };
    let collapsed: String = inner.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(120).collect()
}

fn parse_single_conv(
    db_path: &Path,
    tx_path: &Path,
    sig: AgFileSig,
    home_str: &str,
) -> Option<ParsedAgConv> {
    let cid = db_path.file_stem()?.to_string_lossy().to_string();

    // 优先标准只读打开并等待最多 500ms 写锁，避免过早降级 immutable 漏读 WAL 最新数据
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
    .and_then(|c| {
        let _ = c.busy_timeout(Duration::from_millis(500));
        if c.query_row("SELECT count(*) FROM gen_metadata", [], |r| {
            r.get::<_, i64>(0)
        })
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

    let project = extract_workspace(&conn, home_str);

    let mut times: HashMap<i64, i64> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT idx, metadata FROM steps WHERE metadata IS NOT NULL")
    {
        if let Ok(rows) = stmt.query_map([], |row| {
            let idx: i64 = row.get(0)?;
            let meta: Vec<u8> = row.get(1)?;
            Ok((idx, meta))
        }) {
            for r in rows.flatten() {
                let f = parse_proto_fields(&r.1);
                if let Some(ProtoVal::Bytes(created)) = f.get(&1) {
                    let cf = parse_proto_fields(created);
                    if let Some(ProtoVal::Varint(ts)) = cf.get(&1) {
                        times.insert(r.0, *ts as i64);
                    }
                }
            }
        }
    }

    let mut gens = Vec::new();
    let mut skipped_zero: u64 = 0;

    if let Ok(mut stmt) = conn.prepare("SELECT data FROM gen_metadata ORDER BY idx") {
        if let Ok(rows) = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0)) {
            for data in rows.flatten() {
                let rec = parse_proto_fields(&data);
                let Some(ProtoVal::Bytes(chat_bytes)) = rec.get(&1) else {
                    continue;
                };
                let chat = parse_proto_fields(chat_bytes);
                let usage = match chat.get(&4) {
                    Some(ProtoVal::Bytes(ub)) => parse_proto_fields(ub),
                    _ => HashMap::new(),
                };
                let inp = match usage.get(&2) {
                    Some(ProtoVal::Varint(v)) => *v,
                    _ => 0,
                };
                let out = match usage.get(&3) {
                    Some(ProtoVal::Varint(v)) => *v,
                    _ => 0,
                };
                let cache = match usage.get(&5) {
                    Some(ProtoVal::Varint(v)) => *v,
                    _ => 0,
                };
                let mid = match usage.get(&7) {
                    Some(ProtoVal::Bytes(b)) if !b.is_empty() => Some(hex_encode(b)),
                    _ => None,
                };
                if mid.is_none() && inp == 0 && cache == 0 && out == 0 {
                    skipped_zero += 1;
                    continue;
                }

                let ts_sec = match rec.get(&2) {
                    Some(ProtoVal::Bytes(steps_raw)) if !steps_raw.is_empty() => {
                        read_varint(steps_raw, 0)
                            .and_then(|(first_step, _)| times.get(&(first_step as i64)).copied())
                    }
                    Some(ProtoVal::Varint(step_idx)) => times.get(&(*step_idx as i64)).copied(),
                    _ => None,
                };

                let model_bytes = match chat.get(&21) {
                    Some(ProtoVal::Bytes(b)) => Some(*b),
                    _ => match chat.get(&19) {
                        Some(ProtoVal::Bytes(b)) => Some(*b),
                        _ => None,
                    },
                };
                let raw_name = model_bytes
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_else(|| "未知模型".into());
                let (model, thinking) = split_model_thinking(&raw_name);

                gens.push(RawAgGen {
                    mid,
                    ts_sec,
                    model,
                    thinking,
                    input: inp,
                    cache_read: cache,
                    output: out,
                });
            }
        }
    }

    let mut transcript = Vec::new();
    if tx_path.exists() {
        if let Ok(content) = fs::read_to_string(tx_path) {
            for line in content.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(obj) = serde_json::from_str::<serde_json::Value>(line) else {
                    continue;
                };
                let ts_sec = obj
                    .get("created_at")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.timestamp());
                let src = obj.get("source").and_then(|v| v.as_str()).unwrap_or("");
                let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let is_user_prompt = src == "USER_EXPLICIT" && typ == "USER_INPUT";
                let prompt_text = if is_user_prompt {
                    let cleaned = clean_prompt_text(
                        obj.get("content").and_then(|v| v.as_str()).unwrap_or(""),
                    );
                    if cleaned.is_empty() {
                        None
                    } else {
                        Some(cleaned)
                    }
                } else {
                    None
                };
                let is_error = typ == "ERROR_MESSAGE";
                let is_checkpoint = typ == "CHECKPOINT";
                let mut tool_names = Vec::new();
                if let Some(arr) = obj.get("tool_calls").and_then(|v| v.as_array()) {
                    for tc in arr {
                        if let Some(name) = tc.get("name").and_then(|v| v.as_str()) {
                            if !name.is_empty() {
                                tool_names.push(name.to_string());
                            }
                        }
                    }
                }
                if ts_sec.is_some()
                    || is_user_prompt
                    || is_error
                    || is_checkpoint
                    || !tool_names.is_empty()
                {
                    transcript.push(RawAgTranscriptItem {
                        ts_sec,
                        is_user_prompt,
                        prompt_text,
                        is_error,
                        is_checkpoint,
                        tool_names,
                    });
                }
            }
        }
    }

    Some(ParsedAgConv {
        sig,
        cid,
        project,
        skipped_zero,
        gens,
        transcript,
    })
}

pub fn sync_and_aggregate(
    cache: &mut HashMap<PathBuf, ParsedAgConv>,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<AgAggregateResult> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let home_str = home.to_string_lossy().to_string();
    let conv_dir = home.join(".gemini/antigravity/conversations");
    let brain_dir = home.join(".gemini/antigravity/brain");

    let mut db_files: Vec<PathBuf> = if conv_dir.exists() {
        fs::read_dir(&conv_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("db"))
            .collect()
    } else {
        Vec::new()
    };
    db_files.sort();

    let prev_len = cache.len();
    let live_set: HashSet<PathBuf> = db_files.iter().cloned().collect();
    cache.retain(|k, _| live_set.contains(k));
    let removed_any = cache.len() != prev_len;

    let mut to_parse: Vec<(PathBuf, PathBuf, AgFileSig)> = Vec::new();
    for db_path in &db_files {
        let cid = db_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
        let tx_path = brain_dir
            .join(&cid)
            .join(".system_generated/logs/transcript.jsonl");
        let (db_mtime_ms, db_size) = file_meta_sig(db_path);
        let (wal_mtime_ms, wal_size) = file_meta_sig(&wal_path);
        let (tx_mtime_ms, tx_size) = file_meta_sig(&tx_path);
        let sig = AgFileSig {
            db_mtime_ms,
            db_size,
            wal_mtime_ms,
            wal_size,
            tx_mtime_ms,
            tx_size,
        };
        let needs_parse = cache.get(db_path).is_none_or(|entry| entry.sig != sig);
        if needs_parse {
            to_parse.push((db_path.clone(), tx_path, sig));
        }
    }

    if !force_reaggregate && !removed_any && to_parse.is_empty() {
        return None;
    }

    if !to_parse.is_empty() {
        let parsed: Vec<(PathBuf, Option<ParsedAgConv>)> = to_parse
            .into_par_iter()
            .map(|(db_path, tx_path, sig)| {
                let res = parse_single_conv(&db_path, &tx_path, sig, &home_str);
                (db_path, res)
            })
            .collect();
        for (p, item) in parsed {
            if let Some(conv) = item {
                cache.insert(p, conv);
            }
        }
    }

    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut skipped_zero: u64 = 0;
    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut unified_events: Vec<UnifiedAgEvent> = Vec::new();

    // usage_map[(day, hr, proj, model, thinking)] = (n, in, cr, out, cost, ci, ccr, co, cache_saved)
    #[allow(clippy::type_complexity)]
    let mut usage_map: HashMap<
        (String, u32, String, String, String),
        (u64, u64, u64, u64, f64, f64, f64, f64, f64),
    > = HashMap::new();
    let mut prompts_map: HashMap<(String, u32, String), u64> = HashMap::new();
    let mut tools_map: HashMap<(String, String, String), u64> = HashMap::new();
    let mut events_map: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut session_days: HashSet<(String, String)> = HashSet::new();
    let mut activity: Vec<(i64, String, String)> = Vec::new();

    struct SessAcc {
        id: String,
        project: String,
        start_ts: Option<i64>,
        title: String,
        prompts: u64,
        calls: u64,
        tools: u64,
        errors: u64,
        inp: u64,
        cr: u64,
        out: u64,
        cost: f64,
        models: HashMap<String, u64>,
        thinkings: HashMap<String, u64>,
    }
    let mut sessions: HashMap<String, SessAcc> = HashMap::new();

    for db_path in &db_files {
        let Some(conv) = cache.get(db_path) else {
            continue;
        };
        skipped_zero += conv.skipped_zero;
        let cid = conv.cid.clone();
        let project = conv.project.clone();

        let first_title = conv
            .transcript
            .iter()
            .find_map(|t| t.prompt_text.clone())
            .unwrap_or_default();
        let fallback_ts = conv
            .gens
            .iter()
            .filter_map(|g| g.ts_sec)
            .chain(conv.transcript.iter().filter_map(|t| t.ts_sec))
            .min();

        let sess = sessions.entry(cid.clone()).or_insert_with(|| SessAcc {
            id: cid.clone(),
            project: project.clone(),
            start_ts: None,
            title: first_title.clone(),
            prompts: 0,
            calls: 0,
            tools: 0,
            errors: 0,
            inp: 0,
            cr: 0,
            out: 0,
            cost: 0.0,
            models: HashMap::new(),
            thinkings: HashMap::new(),
        });

        for g in &conv.gens {
            if let Some(ref mid) = g.mid {
                if !seen_ids.insert(mid.clone()) {
                    continue;
                }
            }
            let Some(ts_sec) = g.ts_sec.or(fallback_ts) else {
                continue;
            };
            let Some(dt) = Local.timestamp_opt(ts_sec, 0).single() else {
                continue;
            };
            let day_str = dt.format("%Y-%m-%d").to_string();

            let cb = match pricing.antigravity_cost(&g.model, g.input, g.cache_read, g.output) {
                Some(b) => b,
                None => {
                    *unpriced.entry(g.model.clone()).or_insert(0) += 1;
                    CostBreakdown::default()
                }
            };
            let cost = cb.total();

            if sess.start_ts.is_none_or(|s| ts_sec < s) {
                sess.start_ts = Some(ts_sec);
            }
            activity.push((ts_sec, project.clone(), cid.clone()));
            session_days.insert((day_str.clone(), cid.clone()));

            let b = usage_map
                .entry((
                    day_str.clone(),
                    dt.hour(),
                    project.clone(),
                    g.model.clone(),
                    g.thinking.clone(),
                ))
                .or_insert((0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0.0));
            b.0 += 1;
            b.1 += g.input;
            b.2 += g.cache_read;
            b.3 += g.output;
            b.4 += cost;
            b.5 += cb.c_in;
            b.6 += cb.c_cr;
            b.7 += cb.c_out;
            b.8 += cb.cache_saved;

            sess.calls += 1;
            sess.inp += g.input;
            sess.cr += g.cache_read;
            sess.out += g.output;
            sess.cost += cost;
            *sess.models.entry(g.model.clone()).or_insert(0) += 1;
            *sess.thinkings.entry(g.thinking.clone()).or_insert(0) += 1;

            unified_events.push(UnifiedAgEvent {
                session: cid.clone(),
                project: project.clone(),
                session_title: if sess.title.is_empty() {
                    cid.chars().take(12).collect()
                } else {
                    sess.title.clone()
                },
                ts_ms: ts_sec * 1000,
                date: day_str,
                model: g.model.clone(),
                thinking: g.thinking.clone(),
                input: g.input,
                cache_read: g.cache_read,
                output: g.output,
                cost,
                ci: cb.c_in,
                ccr: cb.c_cr,
                co: cb.c_out,
            });
        }

        for item in &conv.transcript {
            let dt_opt = item.ts_sec.and_then(|s| Local.timestamp_opt(s, 0).single());
            let day_str = if let (Some(ts), Some(dt)) = (item.ts_sec, dt_opt) {
                if sess.start_ts.is_none_or(|s| ts < s) {
                    sess.start_ts = Some(ts);
                }
                activity.push((ts, project.clone(), cid.clone()));
                let ds = dt.format("%Y-%m-%d").to_string();
                session_days.insert((ds.clone(), cid.clone()));
                Some(ds)
            } else {
                sess.start_ts
                    .and_then(|ts| Local.timestamp_opt(ts, 0).single())
                    .map(|dt| dt.format("%Y-%m-%d").to_string())
            };

            if item.is_user_prompt {
                sess.prompts += 1;
                if let Some(dt) = dt_opt {
                    let ds = dt.format("%Y-%m-%d").to_string();
                    *prompts_map
                        .entry((ds, dt.hour(), project.clone()))
                        .or_insert(0) += 1;
                }
                if sess.title.is_empty() {
                    if let Some(ref txt) = item.prompt_text {
                        sess.title = txt.clone();
                    }
                }
            } else if item.is_error {
                sess.errors += 1;
                if let Some(ref ds) = day_str {
                    events_map.entry(ds.clone()).or_insert((0, 0)).0 += 1;
                }
            } else if item.is_checkpoint {
                if let Some(ref ds) = day_str {
                    events_map.entry(ds.clone()).or_insert((0, 0)).1 += 1;
                }
            }

            for tname in &item.tool_names {
                sess.tools += 1;
                if let Some(ref ds) = day_str {
                    *tools_map
                        .entry((ds.clone(), project.clone(), tname.clone()))
                        .or_insert(0) += 1;
                }
            }
        }
    }

    // 活跃时长（间隔 <= 10 分钟计入，全局并发去重）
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
    for (ts, _, cid) in &activity {
        if let Some(prev) = last_in_sess.get(cid) {
            let gap = ts - prev;
            if (0..=600).contains(&gap) {
                *active_sess.entry(cid.clone()).or_insert(0.0) += gap as f64 / 60.0;
            }
        }
        last_in_sess.insert(cid.clone(), *ts);
    }

    let mut valid_sessions: Vec<SessAcc> = sessions
        .into_values()
        .filter(|s| s.start_ts.is_some() && (s.calls > 0 || s.prompts > 0))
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
        *proj_score.entry(proj.clone()).or_insert(0.0) += b.4;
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
        *model_score.entry(m.clone()).or_insert(0) += b.1 + b.2 + b.3;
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

    let sess_i: HashMap<String, usize> = valid_sessions
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();

    let think_idx = |t: &str| -> usize {
        THINKING_ORDER
            .iter()
            .position(|&x| x == t)
            .unwrap_or(THINKING_ORDER.len() - 1)
    };

    let usage_rows = usage_map
        .into_iter()
        .map(|((d, hr, proj, m, th), b)| {
            AgUsageRow(
                day_idx(&d),
                hr,
                proj_i[&proj],
                model_i[&m],
                think_idx(&th),
                b.0,
                b.1,
                b.2,
                b.3,
                round4(b.4),
                round4(b.5),
                round4(b.6),
                round4(b.7),
                round4(b.8),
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

    let event_rows = events_map
        .into_iter()
        .map(|(d, (errs, ckpts))| (day_idx(&d), errs, ckpts))
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, cid)| Some((day_idx(&d), *sess_i.get(&cid)?)))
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
            let top_think = s
                .thinkings
                .iter()
                .max_by_key(|(_, c)| *c)
                .map(|(t, _)| think_idx(t))
                .unwrap_or(THINKING_ORDER.len() - 1);
            let title = if s.title.is_empty() {
                s.id.chars().take(12).collect()
            } else {
                s.title
            };
            AgSessionRow {
                proj_idx: *proj_i.get(&s.project).unwrap_or(&0),
                day_idx: day_idx(&dt.format("%Y-%m-%d").to_string()),
                hour: dt.hour(),
                minute: dt.minute(),
                prompts: s.prompts,
                active_min: round1(*active_sess.get(&s.id).unwrap_or(&0.0)),
                calls: s.calls,
                tools: s.tools,
                errors: s.errors,
                r#in: s.inp,
                cr: s.cr,
                out: s.out,
                cost: round4(s.cost),
                top_model_idx: top_model,
                top_think_idx: top_think,
                title,
            }
        })
        .collect();

    let detail = AntigravityDetail {
        first_day: first_day.format("%Y-%m-%d").to_string(),
        today: today.format("%Y-%m-%d").to_string(),
        day_count: (today - first_day).num_days() + 1,
        idle_gap_minutes: 10,
        db_files: db_files.len(),
        skipped_zero,
        unpriced: unpriced.clone(),
        projects,
        models,
        thinkings: THINKING_ORDER.iter().map(|s| s.to_string()).collect(),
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
    };

    Some(AgAggregateResult {
        events: unified_events,
        detail,
        skipped_zero,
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
