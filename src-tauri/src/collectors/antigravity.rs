use super::common::{
    build_ranked_index, compute_active_minutes, day_offset, fallback_session_title, file_meta_sig,
    find_first_day, list_files, open_sqlite_readonly, read_text_if_exists, round1, round2, round4,
    shorten_home, should_replace_db_cache, top_key_stable, valid_agg_duration_ms, valid_ttft_ms,
    DbReadState, OptKey128, ReadonlyDb, StrPool,
};
use super::file_cache::FileCache;
use super::{PlatformSummary, PlatformSummaryBuilder, UnifiedEvent};
use crate::models::{AgSessionRow, AgUsageRow, AntigravityDetail};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use rayon::prelude::*;
use rusqlite::Connection;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const THINKING_ORDER: [&str; 5] = ["Low", "Medium", "High", "XHigh", "未记录"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgFileSig {
    pub db_mtime_ms: u128,
    pub db_size: u64,
    pub wal_mtime_ms: u128,
    pub wal_size: u64,
    pub tx_mtime_ms: u128,
    pub tx_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawAgGen {
    pub mid: OptKey128,
    pub ts_sec: Option<i64>,
    pub model: Arc<str>,
    pub thinking: Arc<str>,
    pub input: u64,
    pub cache_read: u64,
    pub output: u64,
    pub ttft_ms: Option<u64>,
    pub decode_ms: Option<u64>,
    pub e2e_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawAgTranscriptItem {
    pub ts_sec: Option<i64>,
    pub is_user_prompt: bool,
    pub is_error: bool,
    pub is_checkpoint: bool,
    pub tool_names: Box<[Arc<str>]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct AgCacheMeta {
    pub sig: AgFileSig,
    /// 数据来自降级读取，可能缺少 WAL 中的最新写入
    pub degraded: bool,
    /// 待重读：降级读取的结果，或因降级读取而保留的上一次完整结果；即使文件签名未变也需要重读
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ParsedAgConv {
    meta: AgCacheMeta,
    pub cid: String,
    pub project: String,
    pub title: String,
    pub gens: Vec<RawAgGen>,
    pub transcript: Vec<RawAgTranscriptItem>,
}

impl DbReadState for AgCacheMeta {
    fn degraded(&self) -> bool {
        self.degraded
    }

    fn mark_stale(&mut self) {
        self.stale = true;
    }
}

pub struct AgAggregateResult {
    pub summary: PlatformSummary,
    pub detail: Arc<AntigravityDetail>,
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

fn parse_proto_duration_ms(data: &[u8]) -> Option<u64> {
    let f = parse_proto_fields(data);
    let secs = match f.get(&1) {
        Some(ProtoVal::Varint(v)) => *v,
        _ => 0,
    };
    let nanos = match f.get(&2) {
        Some(ProtoVal::Varint(v)) => *v,
        _ => 0,
    };
    if secs == 0 && nanos == 0 {
        return None;
    }
    Some(secs.saturating_mul(1000).saturating_add(nanos / 1_000_000))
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

fn extract_workspace(conn: &Connection, home: &Path) -> String {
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
    shorten_home(Path::new(stripped), home)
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
    home: &Path,
) -> Option<ParsedAgConv> {
    let cid = db_path.file_stem()?.to_string_lossy().to_string();
    let ReadonlyDb { conn, degraded } =
        open_sqlite_readonly(db_path, "SELECT count(*) FROM gen_metadata")?;
    let project = extract_workspace(&conn, home);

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

    let mut pool = StrPool::default();
    let mut gens = Vec::new();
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
                    Some(ProtoVal::Bytes(b)) if !b.is_empty() => {
                        OptKey128::hash_str(&hex_encode(b))
                    }
                    _ => OptKey128::NONE,
                };
                if mid.get().is_none() && inp == 0 && cache == 0 && out == 0 {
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

                // chat 字段 11 为首字延迟（TTFT），字段 12 为流式解码耗时，均为 google.protobuf.Duration
                let ttft_ms = match chat.get(&11) {
                    Some(ProtoVal::Bytes(b)) => parse_proto_duration_ms(b),
                    _ => None,
                };
                let decode_ms = match chat.get(&12) {
                    Some(ProtoVal::Bytes(b)) => parse_proto_duration_ms(b),
                    _ => None,
                };
                let e2e_ms = match (ttft_ms, decode_ms) {
                    (Some(t), Some(d)) => Some(t.saturating_add(d)),
                    (None, Some(d)) => Some(d),
                    (Some(t), None) => Some(t),
                    (None, None) => None,
                };

                gens.push(RawAgGen {
                    mid,
                    ts_sec,
                    model: pool.intern(&model),
                    thinking: pool.intern(&thinking),
                    input: inp,
                    cache_read: cache,
                    output: out,
                    ttft_ms,
                    decode_ms,
                    e2e_ms,
                });
            }
        }
    }

    // 转录读取出错时整个会话返回 None，由调用方保留上次的完整结果并在稍后重试
    let tx_text = read_text_if_exists(tx_path)?;
    let mut title = String::new();
    let mut transcript = Vec::new();
    if let Some(content) = tx_text {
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
            if is_user_prompt && title.is_empty() {
                let cleaned =
                    clean_prompt_text(obj.get("content").and_then(|v| v.as_str()).unwrap_or(""));
                if !cleaned.is_empty() {
                    title = cleaned;
                }
            }
            let is_error = typ == "ERROR_MESSAGE";
            let is_checkpoint = typ == "CHECKPOINT";
            let mut tool_names = Vec::new();
            if let Some(arr) = obj.get("tool_calls").and_then(|v| v.as_array()) {
                for tc in arr {
                    if let Some(name) = tc.get("name").and_then(|v| v.as_str()) {
                        if !name.is_empty() {
                            tool_names.push(pool.intern(name));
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
                    is_error,
                    is_checkpoint,
                    tool_names: tool_names.into_boxed_slice(),
                });
            }
        }
    }

    gens.shrink_to_fit();
    transcript.shrink_to_fit();

    Some(ParsedAgConv {
        meta: AgCacheMeta {
            sig,
            degraded,
            stale: degraded,
        },
        cid,
        project,
        title,
        gens,
        transcript,
    })
}

pub(super) fn sync_and_aggregate(
    cache: &mut FileCache<AgCacheMeta, ParsedAgConv>,
    home: &Path,
    pricing: &PricingTable,
    today: NaiveDate,
    force_reaggregate: bool,
) -> Option<AgAggregateResult> {
    let conv_dir = home.join(".gemini/antigravity/conversations");
    let brain_dir = home.join(".gemini/antigravity/brain");

    let (db_files, listed_ok) = if home.as_os_str().is_empty() {
        (Vec::new(), true)
    } else if let Some(files) = list_files(&conv_dir, 1, |p| {
        p.extension().and_then(|s| s.to_str()) == Some("db")
    }) {
        (files, true)
    } else {
        // 目录列举出错时沿用已缓存的文件，不触发无效重扫与无意义重聚合
        let mut cached: Vec<PathBuf> = cache.keys().cloned().collect();
        cached.sort();
        (cached, false)
    };

    let mut removed_any = false;
    let mut to_parse: Vec<(PathBuf, PathBuf, AgFileSig)> = Vec::new();
    if listed_ok {
        let live_set: HashSet<&Path> = db_files.iter().map(PathBuf::as_path).collect();
        removed_any = cache.retain(|path| live_set.contains(path));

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
            if cache
                .current_metadata(db_path)
                .is_none_or(|entry| entry.sig != sig || entry.stale)
            {
                to_parse.push((db_path.clone(), tx_path, sig));
            }
        }
    }

    if !force_reaggregate && !removed_any && to_parse.is_empty() {
        return None;
    }

    if !to_parse.is_empty() {
        let parsed: Vec<(PathBuf, Option<ParsedAgConv>)> = to_parse
            .into_par_iter()
            .map(|(db_path, tx_path, sig)| {
                let res = parse_single_conv(&db_path, &tx_path, sig, home);
                (db_path, res)
            })
            .collect();
        for (p, item) in parsed {
            if let Some(conv) = item {
                if should_replace_db_cache(cache.metadata_mut(&p), &conv.meta) {
                    cache.insert(p, conv.meta.clone(), conv);
                }
            }
        }
    }

    let mut seen_ids: FxHashSet<u128> = FxHashSet::default();
    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut summary_builder = PlatformSummaryBuilder::new("antigravity", today);

    #[derive(Default)]
    struct AgUsageBucket {
        n: u64,
        inp: u64,
        cr: u64,
        out: u64,
        cost: f64,
        ci: f64,
        ccr: f64,
        co: f64,
        cache_saved: f64,
        tps_out: u64,
        tps_ms: u64,
        dec_out: u64,
        dec_ms: u64,
        ttft_ms: u64,
        ttft_n: u64,
    }
    let mut usage_map: HashMap<(NaiveDate, u32, String, String, String), AgUsageBucket> =
        HashMap::new();
    let mut prompts_map: HashMap<(NaiveDate, u32, String), u64> = HashMap::new();
    let mut tools_map: HashMap<(NaiveDate, String, String), u64> = HashMap::new();
    let mut events_map: BTreeMap<NaiveDate, (u64, u64)> = BTreeMap::new();
    let mut session_days: HashSet<(NaiveDate, String)> = HashSet::new();
    let mut activity: Vec<(i64, String, String)> = Vec::new();

    struct SessAcc {
        id: String,
        project: String,
        start_ts: Option<i64>,
        title: String,
        prompts: u64,
        calls: u64,
        tools: u64,
        inp: u64,
        cr: u64,
        out: u64,
        cost: f64,
        models: HashMap<String, u64>,
        thinkings: HashMap<String, u64>,
    }
    let mut sessions: HashMap<String, SessAcc> = HashMap::new();

    for db_path in &db_files {
        let Some(conv) = cache.get(db_path).ok()? else {
            continue;
        };
        let cid = conv.cid.clone();
        let project = conv.project.clone();

        let first_title = conv.title.clone();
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
            inp: 0,
            cr: 0,
            out: 0,
            cost: 0.0,
            models: HashMap::new(),
            thinkings: HashMap::new(),
        });

        for g in &conv.gens {
            if let Some(mid) = g.mid.get() {
                if !seen_ids.insert(mid) {
                    continue;
                }
            }
            let Some(ts_sec) = g.ts_sec.or(fallback_ts) else {
                continue;
            };
            let Some(dt) = Local.timestamp_opt(ts_sec, 0).single() else {
                continue;
            };
            let day = dt.date_naive();

            let cb = match pricing.antigravity_cost(&g.model, g.input, g.cache_read, g.output) {
                Some(b) => b,
                None => {
                    *unpriced.entry(g.model.to_string()).or_insert(0) += 1;
                    CostBreakdown::default()
                }
            };
            let cost = cb.total();

            if sess.start_ts.is_none_or(|s| ts_sec < s) {
                sess.start_ts = Some(ts_sec);
            }
            activity.push((ts_sec, project.clone(), cid.clone()));
            session_days.insert((day, cid.clone()));

            let b = usage_map
                .entry((
                    day,
                    dt.hour(),
                    project.clone(),
                    g.model.to_string(),
                    g.thinking.to_string(),
                ))
                .or_default();
            b.n += 1;
            b.inp += g.input;
            b.cr += g.cache_read;
            b.out += g.output;
            b.cost += cost;
            b.ci += cb.c_in;
            b.ccr += cb.c_cr;
            b.co += cb.c_out;
            b.cache_saved += cb.cache_saved;
            if let Some(ms) = valid_agg_duration_ms(g.output, g.e2e_ms) {
                b.tps_out += g.output;
                b.tps_ms += ms;
            }
            if let Some(ms) = valid_agg_duration_ms(g.output, g.decode_ms) {
                b.dec_out += g.output;
                b.dec_ms += ms;
            }
            if let Some(ms) = valid_ttft_ms(g.ttft_ms) {
                b.ttft_ms += ms;
                b.ttft_n += 1;
            }

            sess.calls += 1;
            sess.inp += g.input;
            sess.cr += g.cache_read;
            sess.out += g.output;
            sess.cost += cost;
            *sess.models.entry(g.model.to_string()).or_insert(0) += 1;
            *sess.thinkings.entry(g.thinking.to_string()).or_insert(0) += 1;

            summary_builder.push(UnifiedEvent {
                platform: "antigravity",
                requests: 1,
                session: cid.as_str().into(),
                project: project.as_str().into(),
                session_title: fallback_session_title(&sess.title, &cid).into(),
                ts_ms: ts_sec * 1000,
                date: day,
                model: Arc::clone(&g.model),
                effort: Arc::clone(&g.thinking),
                input: g.input,
                cache_read: g.cache_read,
                cache_write: 0,
                output: g.output,
                cost,
                ci: cb.c_in,
                ccr: cb.c_cr,
                ccw: 0.0,
                co: cb.c_out,
                e2e_ms: g.e2e_ms,
                decode_ms: g.decode_ms,
                ttft_ms: g.ttft_ms,
            });
        }

        for item in &conv.transcript {
            let dt_opt = item.ts_sec.and_then(|s| Local.timestamp_opt(s, 0).single());
            let day = if let (Some(ts), Some(dt)) = (item.ts_sec, dt_opt) {
                if sess.start_ts.is_none_or(|s| ts < s) {
                    sess.start_ts = Some(ts);
                }
                activity.push((ts, project.clone(), cid.clone()));
                session_days.insert((dt.date_naive(), cid.clone()));
                Some(dt.date_naive())
            } else {
                sess.start_ts
                    .and_then(|ts| Local.timestamp_opt(ts, 0).single())
                    .map(|dt| dt.date_naive())
            };

            if item.is_user_prompt {
                sess.prompts += 1;
                if let Some(dt) = dt_opt {
                    *prompts_map
                        .entry((dt.date_naive(), dt.hour(), project.clone()))
                        .or_insert(0) += 1;
                }
            } else if item.is_error {
                if let Some(d) = day {
                    events_map.entry(d).or_insert((0, 0)).0 += 1;
                }
            } else if item.is_checkpoint {
                if let Some(d) = day {
                    events_map.entry(d).or_insert((0, 0)).1 += 1;
                }
            }

            for tname in item.tool_names.iter() {
                sess.tools += 1;
                if let Some(d) = day {
                    *tools_map
                        .entry((d, project.clone(), tname.to_string()))
                        .or_insert(0) += 1;
                }
            }
        }
    }

    let active_stats = compute_active_minutes(&mut activity);
    let mut valid_sessions: Vec<SessAcc> = sessions
        .into_values()
        .filter(|s| s.start_ts.is_some() && (s.calls > 0 || s.prompts > 0))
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
        *proj_score.entry(proj.clone()).or_insert(0) += b.inp + b.cr + b.out;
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
        *model_score.entry(m.clone()).or_insert(0) += b.inp + b.cr + b.out;
    }
    let (models, model_i) = build_ranked_index(model_score);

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
                day_offset(first_day, d),
                hr,
                proj_i[&proj],
                model_i[&m],
                think_idx(&th),
                b.n,
                b.inp,
                b.cr,
                b.out,
                round4(b.cost),
                round4(b.ci),
                round4(b.ccr),
                round4(b.co),
                round4(b.cache_saved),
                b.tps_out,
                b.tps_ms,
                b.dec_out,
                b.dec_ms,
                b.ttft_ms,
                b.ttft_n,
            )
        })
        .collect();

    let prompt_rows = prompts_map
        .into_iter()
        .filter_map(|((d, hr, proj), cnt)| {
            Some((day_offset(first_day, d), hr, *proj_i.get(&proj)?, cnt))
        })
        .collect();

    let active_rows = active_stats
        .by_slot
        .into_iter()
        .filter_map(|((d, hr, proj), mins)| {
            Some((
                day_offset(first_day, d),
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
                day_offset(first_day, d),
                *proj_i.get(&proj)?,
                *tool_i.get(&t)?,
                cnt,
            ))
        })
        .collect();

    let event_rows = events_map
        .into_iter()
        .map(|(d, (errs, ckpts))| (day_offset(first_day, d), errs, ckpts))
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, cid)| Some((day_offset(first_day, d), *sess_i.get(&cid)?)))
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
            let top_think = top_key_stable(&s.thinkings)
                .map(think_idx)
                .unwrap_or(THINKING_ORDER.len() - 1);
            let title = fallback_session_title(&s.title, &s.id);
            AgSessionRow {
                proj_idx: proj_i[&s.project],
                day_idx: day_offset(first_day, dt.date_naive()),
                hour: dt.hour(),
                minute: dt.minute(),
                prompts: s.prompts,
                active_min: round1(*active_stats.by_session.get(&s.id).unwrap_or(&0.0)),
                calls: s.calls,
                tools: s.tools,
                r#in: s.inp,
                cr: s.cr,
                out: s.out,
                cost: round4(s.cost),
                top_model_idx: top_model,
                top_think_idx: top_think,
                id: s.id,
                title,
            }
        })
        .collect();

    let detail = AntigravityDetail {
        first_day: first_day.format("%Y-%m-%d").to_string(),
        day_count: (today - first_day).num_days() + 1,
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

    cache.spill_cold(|meta| {
        let sig = &meta.sig;
        (!meta.stale).then_some(sig.db_mtime_ms.max(sig.wal_mtime_ms).max(sig.tx_mtime_ms))
    });
    Some(AgAggregateResult {
        summary: summary_builder.finish(),
        detail: Arc::new(detail),
        unpriced,
    })
}

/// 按 Antigravity 本地数据库的 protobuf 布局构造会话库，供解析测试与引擎夹具测试使用
#[cfg(test)]
pub(crate) mod fixture {
    use rusqlite::{params, Connection};
    use std::path::Path;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        while v >= 0x80 {
            out.push((v as u8) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn field_varint(num: u32, v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        varint(u64::from(num) << 3, &mut out);
        varint(v, &mut out);
        out
    }

    fn field_bytes(num: u32, b: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        varint((u64::from(num) << 3) | 2, &mut out);
        varint(b.len() as u64, &mut out);
        out.extend_from_slice(b);
        out
    }

    fn duration(ms: u64) -> Vec<u8> {
        [
            field_varint(1, ms / 1000),
            field_varint(2, (ms % 1000) * 1_000_000),
        ]
        .concat()
    }

    #[derive(Clone, Copy)]
    pub struct Gen<'a> {
        pub step: u64,
        /// true 时步骤号按 packed 字节写入，false 时按单个 varint 写入
        pub packed_step: bool,
        pub model: &'a str,
        pub input: u64,
        pub cache_read: u64,
        pub output: u64,
        pub mid: Option<&'a [u8]>,
        pub ttft_ms: Option<u64>,
        pub decode_ms: Option<u64>,
    }

    /// `steps` 为（步骤号, 创建时刻秒）
    pub fn write_conv(db_path: &Path, workspace: &str, steps: &[(i64, i64)], gens: &[Gen]) {
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let conn = Connection::open(db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE trajectory_metadata_blob (data BLOB);
             CREATE TABLE steps (idx INTEGER PRIMARY KEY, metadata BLOB);
             CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB NOT NULL);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO trajectory_metadata_blob VALUES (?1)",
            [field_bytes(7, workspace.as_bytes())],
        )
        .unwrap();
        for (idx, ts_sec) in steps {
            let created = field_varint(1, *ts_sec as u64);
            conn.execute(
                "INSERT INTO steps VALUES (?1, ?2)",
                params![idx, field_bytes(1, &created)],
            )
            .unwrap();
        }
        for (idx, g) in gens.iter().enumerate() {
            let mut usage = [
                field_varint(2, g.input),
                field_varint(3, g.output),
                field_varint(5, g.cache_read),
            ]
            .concat();
            if let Some(mid) = g.mid {
                usage.extend(field_bytes(7, mid));
            }
            let mut chat = [field_bytes(4, &usage), field_bytes(21, g.model.as_bytes())].concat();
            if let Some(ms) = g.ttft_ms {
                chat.extend(field_bytes(11, &duration(ms)));
            }
            if let Some(ms) = g.decode_ms {
                chat.extend(field_bytes(12, &duration(ms)));
            }
            let step = if g.packed_step {
                let mut packed = Vec::new();
                varint(g.step, &mut packed);
                field_bytes(2, &packed)
            } else {
                field_varint(2, g.step)
            };
            let data = [field_bytes(1, &chat), step].concat();
            conn.execute(
                "INSERT INTO gen_metadata VALUES (?1, ?2)",
                params![idx as i64, data],
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::{write_conv, Gen};
    use super::*;
    use std::fs;

    #[test]
    fn verify_antigravity_parse_proto_gens_and_transcript() {
        let dir = std::env::temp_dir().join(format!("tokenbar_ag_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let home = Path::new("/Users/alice");
        let ts = 1_796_443_200;

        let db_path = dir.join("conversations/c1.db");
        write_conv(
            &db_path,
            "file:///Users/alice/work/app",
            &[(0, ts), (1, ts + 30)],
            &[
                Gen {
                    step: 0,
                    packed_step: true,
                    model: "Gemini 4 Carbon (High)",
                    input: 1000,
                    cache_read: 4000,
                    output: 300,
                    mid: Some(&[0xab, 0xcd]),
                    ttft_ms: Some(1500),
                    decode_ms: Some(2000),
                },
                Gen {
                    step: 1,
                    packed_step: false,
                    model: "Claude Opus 5.5 (Thinking)",
                    input: 200,
                    cache_read: 0,
                    output: 80,
                    mid: None,
                    ttft_ms: None,
                    decode_ms: None,
                },
                // 无用量也无消息 ID 的占位记录跳过
                Gen {
                    step: 1,
                    packed_step: false,
                    model: "Gemini 4 Neon",
                    input: 0,
                    cache_read: 0,
                    output: 0,
                    mid: None,
                    ttft_ms: None,
                    decode_ms: None,
                },
            ],
        );
        let tx_path = dir.join("brain/c1/transcript.jsonl");
        fs::create_dir_all(tx_path.parent().unwrap()).unwrap();
        let tx = [
            r#"{"created_at":"2026-12-05T04:00:00Z","source":"USER_EXPLICIT","type":"USER_INPUT","content":"<USER_REQUEST>\n  修复\n  登录 </USER_REQUEST><ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"}"#,
            r#"{"created_at":"2026-12-05T04:00:10Z","source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"view_file"},{"name":""}]}"#,
            r#"{"type":"ERROR_MESSAGE"}"#,
            r#"{"created_at":"2026-12-05T04:00:40Z","type":"CHECKPOINT"}"#,
            r#"{"type":"SYSTEM_NOTE"}"#,
        ];
        fs::write(&tx_path, tx.join("\n")).unwrap();

        let sig = AgFileSig {
            db_mtime_ms: 1,
            db_size: 1,
            wal_mtime_ms: 0,
            wal_size: 0,
            tx_mtime_ms: 1,
            tx_size: 1,
        };
        let conv = parse_single_conv(&db_path, &tx_path, sig.clone(), home).unwrap();

        let outside_db = dir.join("conversations/c2.db");
        write_conv(&outside_db, "outside-of-project", &[], &[]);
        let outside =
            parse_single_conv(&outside_db, &dir.join("missing.jsonl"), sig, home).unwrap();
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(conv.cid, "c1");
        assert!(!conv.meta.degraded && !conv.meta.stale);
        assert_eq!(conv.project, "~/work/app");
        assert_eq!(conv.gens.len(), 2);

        let a = &conv.gens[0];
        assert_eq!(a.mid, OptKey128::hash_str("abcd"));
        assert_eq!(a.ts_sec, Some(ts));
        assert_eq!((&*a.model, &*a.thinking), ("Gemini 4 Carbon", "High"));
        assert_eq!((a.input, a.cache_read, a.output), (1000, 4000, 300));
        assert_eq!(
            (a.ttft_ms, a.decode_ms, a.e2e_ms),
            (Some(1500), Some(2000), Some(3500))
        );

        // 括号内不是已知思考档位时归为未记录
        let b = &conv.gens[1];
        assert_eq!(b.mid, OptKey128::NONE);
        assert_eq!(b.ts_sec, Some(ts + 30));
        assert_eq!((&*b.model, &*b.thinking), ("Claude Opus 5.5", "未记录"));
        assert_eq!(b.e2e_ms, None);

        // 无时间戳且非提问、报错、检查点或工具调用的记录不保留
        assert_eq!(conv.transcript.len(), 4);
        assert_eq!(conv.title, "修复 登录");
        let t = &conv.transcript;
        assert!(t[0].is_user_prompt);
        assert_eq!(
            t[1].tool_names.iter().map(|s| &**s).collect::<Vec<_>>(),
            ["view_file"]
        );
        assert!(t[2].is_error && t[2].ts_sec.is_none());
        assert!(t[3].is_checkpoint);

        assert_eq!(outside.project, "独立对话");
        assert!(outside.gens.is_empty() && outside.transcript.is_empty());
    }
}
