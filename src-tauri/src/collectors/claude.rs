use super::common::{
    build_ranked_index, compute_active_minutes, day_offset, fallback_session_title, file_sig,
    find_first_day, find_git_root_path, key128, list_files, round1, round2, round4, shorten_home,
    valid_agg_duration_ms, FileSig, Key128, LocalClock, OptKey128, StrPool, TextLines,
    READ_BUF_BYTES,
};
use super::file_cache::FileCache;
use super::log_json::LogJson::{self, Array, Object, Value};
use super::{PlatformSummary, PlatformSummaryBuilder, UnifiedEvent};
use crate::models::{ClaudeDetail, ClaudeSessionRow, ClaudeUsageRow};
use crate::pricing::{CostBreakdown, PricingTable};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Take};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use xxhash_rust::xxh3::Xxh3Default;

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
const CHECKPOINT_MIN_BYTES: u64 = 4 * 1024 * 1024;

const LOG_RECORD: LogJson = Object(&[
    ("type", Value),
    ("uuid", Value),
    ("sessionId", Value),
    ("aiTitle", Value),
    ("customTitle", Value),
    ("timestamp", Value),
    ("id", Value),
    ("subtype", Value),
    ("cwd", Value),
    ("isMeta", Value),
    ("isSidechain", Value),
    ("isCompactSummary", Value),
    ("origin", Object(&[("kind", Value)])),
    ("entrypoint", Value),
    ("requestId", Value),
    ("requestRef", Value),
    ("effort", Value),
    (
        "message",
        Object(&[
            (
                "content",
                Array(&Object(&[
                    ("type", Value),
                    ("text", Value),
                    ("name", Value),
                ])),
            ),
            ("usage", Value),
            ("model", Value),
            ("id", Value),
        ]),
    ),
    (
        "toolUseResult",
        Object(&[
            ("type", Value),
            ("structuredPatch", Array(&Object(&[("lines", Value)]))),
            ("content", Value),
        ]),
    ),
]);

const ENTRY_LABELS: [&str; 5] = ["桌面版", "终端版", "VS Code", "SDK", "其他"];
const NO_STR: u32 = u32::MAX;
const NO_TS: i64 = i64::MIN;
const FLAG_PROMPT: u8 = 1 << 0;
const FLAG_IMAGE: u8 = 1 << 1;
const FLAG_INTERRUPT: u8 = 1 << 2;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct ClaudeIterRec {
    model: u32,
    input: u64,
    cache_read: u64,
    cw_5m: u64,
    cw_1h: u64,
    output: u64,
}

/// 计入按日运行事件的 system 记录子类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaudeSystemEvent {
    ApiError,
    CompactBoundary,
    RefusalFallback,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClaudeTitleRec {
    uuid: OptKey128,
    session: u32,
    is_custom: bool,
    title: Box<str>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct ClaudeSystemRec {
    uuid: OptKey128,
    ts_ms: i64,
    event: ClaudeSystemEvent,
}

/// 仅记录会影响会话首工作目录判断的 `(session, cwd)` 首次出现
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct SessionFirstCwd {
    uuid: OptKey128,
    session: u32,
    cwd: u32,
    require_unseen_uuid: bool,
}

/// 包含提问、中断或代码行变更的 user 记录（同时计入活跃时长）
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct ClaudeUserEventRec {
    uuid: OptKey128,
    ts_ms: i64,
    session: u32,
    cwd: u32,
    lines_added: u64,
    lines_removed: u64,
    flags: u8,
    entry_idx: u8,
}

/// 纯活跃度采样（普通 tool_result 与无工具调用的 assistant 记录）
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct ClaudeActivityRec {
    uuid: OptKey128,
    ts_sec: i64,
    session: u32,
    cwd: u32,
}

/// 带工具调用的 assistant 记录（`cwd != NO_STR` 时同时计入活跃时长）
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct ClaudeToolBatch {
    uuid: OptKey128,
    ts_ms: i64,
    session: u32,
    cwd: u32,
    tool_start: u32,
    tool_len: u32,
}

/// 文件内按 `dedup_key` 合并终帧后的紧凑用量记录，迭代列表扁平存放在 `iters` 中
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct ClaudeUsageRec {
    dedup_key: Key128,
    ts_ms: i64,
    end_ts_ms: i64,
    req_start_ts_ms: i64,
    session: u32,
    cwd: u32,
    iter_start: u32,
    iter_len: u16,
    effort_idx: u8,
}

/// 单文件解析后的紧凑列式缓存：文件内字符串表扁平存放在连续 `str_buf` 中并按 `u32` 索引共享，
/// 流式分片在解析阶段即按 `dedup_key` 合并，大幅降低常驻内存与堆分配次数
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ClaudeFileData {
    str_buf: String,
    str_ends: Vec<u32>,
    titles: Vec<ClaudeTitleRec>,
    systems: Vec<ClaudeSystemRec>,
    session_first_cwds: Vec<SessionFirstCwd>,
    user_events: Vec<ClaudeUserEventRec>,
    activities: Vec<ClaudeActivityRec>,
    tool_batches: Vec<ClaudeToolBatch>,
    tool_name_ids: Vec<u32>,
    usages: Vec<ClaudeUsageRec>,
    iters: Vec<ClaudeIterRec>,
}

impl ClaudeFileData {
    fn str_at(&self, idx: u32) -> &str {
        let i = idx as usize;
        let start = if i == 0 {
            0
        } else {
            self.str_ends[i - 1] as usize
        };
        let end = self.str_ends[i] as usize;
        &self.str_buf[start..end]
    }

    fn push_str(&mut self, s: &str) -> u32 {
        let id = self.str_ends.len() as u32;
        self.str_buf.push_str(s);
        self.str_ends.push(self.str_buf.len() as u32);
        id
    }

    fn shrink_to_fit(&mut self) {
        self.str_buf.shrink_to_fit();
        self.str_ends.shrink_to_fit();
        self.titles.shrink_to_fit();
        self.systems.shrink_to_fit();
        self.session_first_cwds.shrink_to_fit();
        self.user_events.shrink_to_fit();
        self.activities.shrink_to_fit();
        self.tool_batches.shrink_to_fit();
        self.tool_name_ids.shrink_to_fit();
        self.usages.shrink_to_fit();
        self.iters.shrink_to_fit();
    }

    fn append(&mut self, other: ClaudeFileData) {
        let mut index: FxHashMap<String, u32> = (0..self.str_ends.len() as u32)
            .map(|i| (self.str_at(i).to_string(), i))
            .collect();
        let mut remap = Vec::with_capacity(other.str_ends.len());
        for i in 0..other.str_ends.len() as u32 {
            let s = other.str_at(i);
            let id = if let Some(&existing) = index.get(s) {
                existing
            } else {
                let next = self.push_str(s);
                index.insert(s.to_string(), next);
                next
            };
            remap.push(id);
        }
        let map_opt = |id: u32| {
            if id == NO_STR {
                NO_STR
            } else {
                remap[id as usize]
            }
        };

        self.titles.extend(other.titles.into_iter().map(|mut t| {
            t.session = remap[t.session as usize];
            t
        }));
        self.systems.extend(other.systems);
        self.session_first_cwds
            .extend(other.session_first_cwds.into_iter().map(|mut s| {
                s.session = remap[s.session as usize];
                s.cwd = remap[s.cwd as usize];
                s
            }));
        self.user_events
            .extend(other.user_events.into_iter().map(|mut u| {
                u.session = remap[u.session as usize];
                u.cwd = remap[u.cwd as usize];
                u
            }));
        self.activities
            .extend(other.activities.into_iter().map(|mut a| {
                a.session = remap[a.session as usize];
                a.cwd = remap[a.cwd as usize];
                a
            }));

        let tool_base = self.tool_name_ids.len() as u32;
        self.tool_name_ids
            .extend(other.tool_name_ids.into_iter().map(|id| remap[id as usize]));
        self.tool_batches
            .extend(other.tool_batches.into_iter().map(|mut b| {
                b.session = remap[b.session as usize];
                b.cwd = map_opt(b.cwd);
                b.tool_start += tool_base;
                b
            }));

        let iter_base = self.iters.len() as u32;
        self.iters.extend(other.iters.into_iter().map(|mut it| {
            it.model = remap[it.model as usize];
            it
        }));
        self.usages.extend(other.usages.into_iter().map(|mut u| {
            u.session = remap[u.session as usize];
            u.cwd = map_opt(u.cwd);
            u.iter_start += iter_base;
            u
        }));
        self.shrink_to_fit();
    }
}

#[derive(Default)]
struct FileStrings {
    index: FxHashMap<Box<str>, u32>,
    buf: String,
    ends: Vec<u32>,
}

impl FileStrings {
    fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.index.get(s) {
            return id;
        }
        let id = self.ends.len() as u32;
        self.buf.push_str(s);
        self.ends.push(self.buf.len() as u32);
        self.index.insert(s.into(), id);
        id
    }

    fn into_flat(mut self) -> (String, Vec<u32>) {
        self.buf.shrink_to_fit();
        self.ends.shrink_to_fit();
        (self.buf, self.ends)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedClaudeFile {
    pub sig: FileSig,
    data: ClaudeFileData,
    checkpoint: Option<ClaudeCheckpoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClaudeCheckpoint {
    digest: u128,
    state: ClaudeParseState,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ClaudeParseState {
    requests: FxHashMap<u128, i64>,
    last_input_ts: Option<i64>,
}

struct ClaudeFileUpdate {
    data: ClaudeFileData,
    checkpoint: Option<ClaudeCheckpoint>,
    resumed: bool,
}

struct ClaudeLogReader {
    file: Take<File>,
    digest: Option<Xxh3Default>,
    ends_at_line: bool,
}

impl Read for ClaudeLogReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.file.read(buf)?;
        if len != 0 {
            if let Some(digest) = self.digest.as_mut() {
                digest.update(&buf[..len]);
            }
            self.ends_at_line = buf[len - 1] == b'\n';
        }
        Ok(len)
    }
}

pub struct ClaudeAggregateResult {
    pub summary: PlatformSummary,
    pub detail: Arc<ClaudeDetail>,
    pub unpriced: BTreeMap<String, u64>,
}

fn entrypoint_idx(ep: Option<&str>) -> u8 {
    match ep.unwrap_or("") {
        "claude-desktop" => 0,
        "cli" => 1,
        "claude-vscode" => 2,
        "sdk-cli" => 3,
        _ => 4,
    }
}

fn effort_index(e: Option<&str>) -> u8 {
    e.and_then(|val| CLAUDE_EFFORTS.iter().position(|&x| x == val))
        .unwrap_or(CLAUDE_EFFORTS.len() - 1) as u8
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
    strings: &mut FileStrings,
) -> Option<ClaudeIterRec> {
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
    Some(ClaudeIterRec {
        model: strings.intern(model),
        input,
        cache_read,
        cw_5m,
        cw_1h,
        output,
    })
}

fn iter_slice_rank(iters: &[ClaudeIterRec]) -> (u64, u64, usize) {
    let out: u64 = iters.iter().map(|i| i.output).sum();
    let inp: u64 = iters
        .iter()
        .map(|i| i.input + i.cache_read + i.cw_5m + i.cw_1h)
        .sum();
    (out, inp, iters.len())
}

fn parse_single_file(
    path: &Path,
    sig: FileSig,
    previous: Option<ParsedClaudeFile>,
) -> Option<ParsedClaudeFile> {
    let Ok(mut update) = parse_file_update(path, &sig, previous.as_ref()) else {
        return previous;
    };
    if update.resumed {
        let mut cached = previous.expect("追加解析需要旧缓存");
        cached.data.append(update.data);
        cached.sig = sig;
        if let (Some(old), Some(next)) = (cached.checkpoint.take(), update.checkpoint.as_mut()) {
            let mut requests = old.state.requests;
            requests.extend(std::mem::take(&mut next.state.requests));
            next.state.requests = requests;
        }
        cached.checkpoint = update.checkpoint;
        return Some(cached);
    }
    Some(ParsedClaudeFile {
        sig,
        data: update.data,
        checkpoint: update.checkpoint,
    })
}

fn parse_file_update(
    path: &Path,
    sig: &FileSig,
    previous: Option<&ParsedClaudeFile>,
) -> io::Result<ClaudeFileUpdate> {
    let file = File::open(path)?.take(sig.size);
    // 只为改动过的大文件计算摘要，冷扫历史会话时只解析一次。
    let mut reader = ClaudeLogReader {
        file,
        digest: (previous.is_some() && sig.size >= CHECKPOINT_MIN_BYTES).then(Xxh3Default::new),
        ends_at_line: false,
    };
    let mut base = None;
    if let Some((old, checkpoint)) = previous
        .filter(|old| old.sig.size <= sig.size)
        .and_then(|old| old.checkpoint.as_ref().map(|checkpoint| (old, checkpoint)))
    {
        let read = io::copy(&mut (&mut reader).take(old.sig.size), &mut io::sink())?;
        if read != old.sig.size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let digest = reader
            .digest
            .as_ref()
            .expect("已有检查点需要校验摘要")
            .digest128();
        if digest == checkpoint.digest {
            base = Some(&checkpoint.state);
        } else {
            reader.file.get_mut().seek(SeekFrom::Start(0))?;
            reader.file.set_limit(sig.size);
            reader.digest = Some(Xxh3Default::new());
            reader.ends_at_line = false;
        }
    }
    let lines = TextLines::new(BufReader::with_capacity(READ_BUF_BYTES, &mut reader));
    let mut state = ClaudeParseState {
        last_input_ts: base.and_then(|prior| prior.last_input_ts),
        ..ClaudeParseState::default()
    };
    let data = parse_claude_lines(lines, path, base, &mut state)?;
    if reader.file.limit() != 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let checkpoint = reader
        .digest
        .filter(|_| reader.ends_at_line)
        .map(|digest| ClaudeCheckpoint {
            digest: digest.digest128(),
            state,
        });
    Ok(ClaudeFileUpdate {
        data,
        checkpoint,
        resumed: base.is_some(),
    })
}

fn parse_claude_lines(
    mut lines: TextLines<impl BufRead>,
    path: &Path,
    base: Option<&ClaudeParseState>,
    state: &mut ClaudeParseState,
) -> io::Result<ClaudeFileData> {
    let fname = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let file_stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut strings = FileStrings::default();
    let mut titles = Vec::new();
    let mut systems = Vec::new();
    let mut session_first_cwds = Vec::new();
    let mut settled_sessions: FxHashSet<u32> = FxHashSet::default();
    let mut user_events = Vec::new();
    let mut activities = Vec::new();
    let mut tool_batches = Vec::new();
    let mut tool_name_ids = Vec::new();
    let mut usages: Vec<ClaudeUsageRec> = Vec::new();
    let mut iters: Vec<ClaudeIterRec> = Vec::new();
    let mut local_usage_idx: FxHashMap<Key128, usize> = FxHashMap::default();
    let mut local_uuids: FxHashSet<u128> = FxHashSet::default();
    let mut has_dead_iters = false;

    let mut iter_scratch: Vec<ClaudeIterRec> = Vec::new();
    let mut tool_scratch: Vec<u32> = Vec::new();

    while let Some(line) = lines.next_line()? {
        if line.is_empty() {
            continue;
        }
        let Ok(d) = LOG_RECORD.parse(&line) else {
            continue;
        };
        let uuid = d
            .get("uuid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map_or(OptKey128::NONE, OptKey128::hash_str);
        let kind = d.get("type").and_then(|v| v.as_str()).unwrap_or("");

        if kind == "ai-title" {
            if let (Some(sid), Some(title)) = (
                d.get("sessionId").and_then(|v| v.as_str()),
                d.get("aiTitle").and_then(|v| v.as_str()),
            ) {
                if uuid.get().is_none_or(|u| local_uuids.insert(u)) {
                    let session = strings.intern(sid);
                    titles.push(ClaudeTitleRec {
                        uuid,
                        session,
                        is_custom: false,
                        title: title.into(),
                    });
                }
            }
            continue;
        }
        if kind == "custom-title" {
            if let (Some(sid), Some(title)) = (
                d.get("sessionId").and_then(|v| v.as_str()),
                d.get("customTitle").and_then(|v| v.as_str()),
            ) {
                if uuid.get().is_none_or(|u| local_uuids.insert(u)) {
                    let session = strings.intern(sid);
                    titles.push(ClaudeTitleRec {
                        uuid,
                        session,
                        is_custom: true,
                        title: title.into(),
                    });
                }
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
                state.requests.insert(key128(id), ts_ms);
            }
            continue;
        }

        if kind == "system" {
            if let Some(sub) = d.get("subtype").and_then(|v| v.as_str()) {
                if sub == "api_error" {
                    // API 报错重试后，下一轮请求起点从报错时刻之后起算，避免混入前次失败耗时
                    state.last_input_ts = Some(ts_ms);
                }
                let event = match sub {
                    "api_error" => Some(ClaudeSystemEvent::ApiError),
                    "compact_boundary" => Some(ClaudeSystemEvent::CompactBoundary),
                    "model_refusal_fallback" => Some(ClaudeSystemEvent::RefusalFallback),
                    _ => None,
                };
                if let Some(event) = event.filter(|_| d.get("cwd").is_some()) {
                    if uuid.get().is_none_or(|u| local_uuids.insert(u)) {
                        systems.push(ClaudeSystemRec { uuid, ts_ms, event });
                    }
                }
            }
            continue;
        }

        if kind == "user" {
            state.last_input_ts = Some(ts_ms);
            let Some(cwd) = d.get("cwd").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(sid) = d.get("sessionId").and_then(|v| v.as_str()) else {
                continue;
            };
            if !uuid.get().is_none_or(|u| local_uuids.insert(u)) {
                continue;
            }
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

            let session = strings.intern(sid);
            let cwd_id = strings.intern(cwd);
            if !settled_sessions.contains(&session) {
                let require_unseen = uuid.get().is_some();
                session_first_cwds.push(SessionFirstCwd {
                    uuid,
                    session,
                    cwd: cwd_id,
                    require_unseen_uuid: require_unseen,
                });
                if !require_unseen {
                    settled_sessions.insert(session);
                }
            }

            if is_prompt || is_interrupt || lines_added > 0 || lines_removed > 0 {
                let mut flags = 0u8;
                if is_prompt {
                    flags |= FLAG_PROMPT;
                }
                if has_image {
                    flags |= FLAG_IMAGE;
                }
                if is_interrupt {
                    flags |= FLAG_INTERRUPT;
                }
                user_events.push(ClaudeUserEventRec {
                    uuid,
                    ts_ms,
                    session,
                    cwd: cwd_id,
                    lines_added,
                    lines_removed,
                    flags,
                    entry_idx: entrypoint_idx(d.get("entrypoint").and_then(|v| v.as_str())),
                });
            } else {
                activities.push(ClaudeActivityRec {
                    uuid,
                    ts_sec: ts_ms.div_euclid(1000),
                    session,
                    cwd: cwd_id,
                });
            }
            continue;
        }

        let Some(msg) = d.get("message").and_then(|v| v.as_object()) else {
            continue;
        };
        let usage = msg.get("usage").and_then(|v| v.as_object());
        tool_scratch.clear();
        if kind == "assistant" {
            if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
                for block in arr {
                    if block.get("type").and_then(|v| v.as_str()) == Some("tool_use") {
                        if let Some(name) = block.get("name").and_then(|v| v.as_str()) {
                            tool_scratch.push(strings.intern(name));
                        }
                    }
                }
            }
        }

        if usage.is_none() && tool_scratch.is_empty() && kind != "assistant" {
            continue;
        }

        let model_raw = msg.get("model").and_then(|v| v.as_str()).unwrap_or("");
        iter_scratch.clear();
        if let Some(u) = usage {
            let multi_iters = u
                .get("iterations")
                .and_then(|v| v.as_array())
                .filter(|arr| arr.len() >= 2);
            if let Some(arr) = multi_iters {
                for item in arr {
                    if let Some(obj) = item.as_object() {
                        if let Some(parsed) = parse_usage_iter(obj, model_raw, &mut strings) {
                            iter_scratch.push(parsed);
                        }
                    }
                }
            }
            if iter_scratch.is_empty() {
                if let Some(parsed) = parse_usage_iter(u, model_raw, &mut strings) {
                    iter_scratch.push(parsed);
                }
            }
        }

        let session = strings.intern(
            d.get("sessionId")
                .and_then(|v| v.as_str())
                .unwrap_or(&file_stem),
        );
        let cwd_id = d
            .get("cwd")
            .and_then(|v| v.as_str())
            .map_or(NO_STR, |s| strings.intern(s));
        if cwd_id != NO_STR && !settled_sessions.contains(&session) {
            session_first_cwds.push(SessionFirstCwd {
                uuid: OptKey128::NONE,
                session,
                cwd: cwd_id,
                require_unseen_uuid: false,
            });
            settled_sessions.insert(session);
        }

        if !iter_scratch.is_empty() {
            let tot_out: u64 = iter_scratch.iter().map(|it| it.output).sum();
            let req_id = d.get("requestId").and_then(|v| v.as_str()).unwrap_or("");
            let msg_id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let dedup_key = if !req_id.is_empty() || !msg_id.is_empty() {
                Key128::hash_str(&format!("{}|{}", req_id, msg_id))
            } else {
                Key128::hash_str(&format!("{}:{}:{}", fname, ts_str, tot_out))
            };
            let effort_idx = effort_index(d.get("effort").and_then(|v| v.as_str()));
            let req_start_ts_ms = d
                .get("requestRef")
                .and_then(|v| v.as_str())
                .and_then(|rref| {
                    let key = key128(rref);
                    state
                        .requests
                        .get(&key)
                        .or_else(|| base.and_then(|checkpoint| checkpoint.requests.get(&key)))
                        .copied()
                })
                .or(state.last_input_ts)
                .unwrap_or(NO_TS);

            if let Some(&idx) = local_usage_idx.get(&dedup_key) {
                let prev = &mut usages[idx];
                let merged_end = prev.end_ts_ms.max(ts_ms);
                let merged_start = if prev.req_start_ts_ms != NO_TS {
                    prev.req_start_ts_ms
                } else {
                    req_start_ts_ms
                };
                let pr_start = prev.iter_start as usize;
                let pr_len = prev.iter_len as usize;
                let pr = iter_slice_rank(&iters[pr_start..pr_start + pr_len]);
                let cr = iter_slice_rank(&iter_scratch);
                let replace = cr > pr || (cr == pr && prev.cwd == NO_STR && cwd_id != NO_STR);
                if replace {
                    prev.session = session;
                    prev.cwd = cwd_id;
                    prev.ts_ms = ts_ms;
                    prev.effort_idx = effort_idx;
                    if iter_scratch.len() == pr_len {
                        iters[pr_start..pr_start + pr_len].copy_from_slice(&iter_scratch);
                    } else {
                        has_dead_iters = true;
                        let new_start = iters.len() as u32;
                        iters.extend_from_slice(&iter_scratch);
                        prev.iter_start = new_start;
                        prev.iter_len = iter_scratch.len() as u16;
                    }
                }
                prev.end_ts_ms = merged_end;
                prev.req_start_ts_ms = merged_start;
            } else {
                let iter_start = iters.len() as u32;
                let iter_len = iter_scratch.len() as u16;
                iters.extend_from_slice(&iter_scratch);
                let idx = usages.len();
                usages.push(ClaudeUsageRec {
                    dedup_key,
                    ts_ms,
                    end_ts_ms: ts_ms,
                    req_start_ts_ms,
                    session,
                    cwd: cwd_id,
                    iter_start,
                    iter_len,
                    effort_idx,
                });
                local_usage_idx.insert(dedup_key, idx);
            }
        }

        if !uuid.get().is_none_or(|u| local_uuids.insert(u)) {
            continue;
        }
        if !tool_scratch.is_empty() {
            let tool_start = tool_name_ids.len() as u32;
            let tool_len = tool_scratch.len() as u32;
            tool_name_ids.extend_from_slice(&tool_scratch);
            tool_batches.push(ClaudeToolBatch {
                uuid,
                ts_ms,
                session,
                cwd: cwd_id,
                tool_start,
                tool_len,
            });
        } else if cwd_id != NO_STR {
            activities.push(ClaudeActivityRec {
                uuid,
                ts_sec: ts_ms.div_euclid(1000),
                session,
                cwd: cwd_id,
            });
        }
    }

    if has_dead_iters {
        let mut compacted = Vec::with_capacity(iters.len());
        for u in &mut usages {
            let s = u.iter_start as usize;
            let e = s + u.iter_len as usize;
            u.iter_start = compacted.len() as u32;
            compacted.extend_from_slice(&iters[s..e]);
        }
        iters = compacted;
    }

    let (str_buf, str_ends) = strings.into_flat();
    let mut data = ClaudeFileData {
        str_buf,
        str_ends,
        titles,
        systems,
        session_first_cwds,
        user_events,
        activities,
        tool_batches,
        tool_name_ids,
        usages,
        iters,
    };
    data.shrink_to_fit();
    Ok(data)
}

pub(super) fn sync_and_aggregate(
    cache: &mut FileCache<FileSig, ParsedClaudeFile>,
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

    let live_set: HashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
    let removed_any = cache.retain(|path| live_set.contains(path));

    let mut to_parse = Vec::new();
    for p in &files {
        let Some(sig) = file_sig(p) else { continue };
        if cache.current_metadata(p) != Some(&sig) {
            to_parse.push((p.clone(), sig, cache.take(p)));
        }
    }

    if !force_reaggregate && !removed_any && to_parse.is_empty() {
        return None;
    }

    if !to_parse.is_empty() {
        let parsed: Vec<(PathBuf, Option<ParsedClaudeFile>)> = to_parse
            .into_par_iter()
            .map(|(p, sig, previous)| {
                let res = parse_single_file(&p, sig, previous);
                (p, res)
            })
            .collect();
        for (p, item) in parsed {
            if let Some(f) = item {
                cache.insert(p, f.sig.clone(), f);
            }
        }
    }

    // 跨文件去重（uuid、请求 ID）以文件路径顺序为准，先出现者生效
    let cached = files
        .iter()
        .filter_map(|path| cache.get(path).transpose())
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let ordered: Vec<_> = cached.iter().map(|file| file.as_ref()).collect();
    let result = aggregate(&ordered, home, pricing, today);
    drop(cached);
    cache.spill_cold(|sig| Some(sig.mtime_ms));
    Some(result)
}

/// 会话的项目归属：会话首个工作目录所在的 Git 根为该会话的项目根；
/// 之后出现在项目根之外、又位于家目录下的工作目录按其自身 Git 根另行归属
struct ProjectResolver<'a> {
    home: &'a Path,
    pool: StrPool,
    git_roots: FxHashMap<&'a str, Arc<str>>,
    session_roots: FxHashMap<&'a str, Arc<str>>,
    resolved: FxHashMap<(&'a str, &'a str), Arc<str>>,
}

impl<'a> ProjectResolver<'a> {
    fn new(home: &'a Path) -> Self {
        Self {
            home,
            pool: StrPool::default(),
            git_roots: FxHashMap::default(),
            session_roots: FxHashMap::default(),
            resolved: FxHashMap::default(),
        }
    }

    fn git_root(&mut self, cwd: &'a str) -> Arc<str> {
        if let Some(hit) = self.git_roots.get(cwd) {
            return Arc::clone(hit);
        }
        let base_cwd = cwd.split("/.claude/worktrees/").next().unwrap_or(cwd);
        let root = find_git_root_path(Path::new(base_cwd), self.home);
        let root = self.pool.intern(&root.to_string_lossy());
        self.git_roots.insert(cwd, Arc::clone(&root));
        root
    }

    fn project(&mut self, cwd: &'a str, session: &'a str) -> Arc<str> {
        if let Some(hit) = self.resolved.get(&(session, cwd)) {
            return Arc::clone(hit);
        }
        let root = match self.session_roots.get(session) {
            Some(root) => Arc::clone(root),
            None => {
                let root = self.git_root(cwd);
                self.session_roots.insert(session, Arc::clone(&root));
                root
            }
        };
        let cwd_path = Path::new(cwd);
        let root_path = Path::new(&*root);
        let project = if cwd_path.starts_with(root_path)
            || (!self.home.as_os_str().is_empty() && !cwd_path.starts_with(self.home))
        {
            root
        } else {
            self.git_root(cwd)
        };
        self.resolved.insert((session, cwd), Arc::clone(&project));
        project
    }
}

fn aggregate<'a>(
    files: &[&'a ParsedClaudeFile],
    home: &'a Path,
    pricing: &PricingTable,
    today: NaiveDate,
) -> ClaudeAggregateResult {
    let mut clock = LocalClock::default();
    let mut projects = ProjectResolver::new(home);
    let uuid_count: usize = files
        .iter()
        .map(|f| {
            f.data.titles.len()
                + f.data.systems.len()
                + f.data.user_events.len()
                + f.data.activities.len()
                + f.data.tool_batches.len()
        })
        .sum();
    let act_count: usize = files
        .iter()
        .map(|f| f.data.user_events.len() + f.data.activities.len() + f.data.tool_batches.len())
        .sum();
    let mut seen_uuids: FxHashSet<u128> =
        FxHashSet::with_capacity_and_hasher(uuid_count, Default::default());
    let first_seen =
        |seen: &mut FxHashSet<u128>, uuid: OptKey128| uuid.get().is_none_or(|u| seen.insert(u));

    let mut titles: FxHashMap<&'a str, &'a str> = FxHashMap::default();
    let mut custom_titles: FxHashMap<&'a str, &'a str> = FxHashMap::default();
    let mut prompts_map: FxHashMap<(NaiveDate, u32, Arc<str>, &'static str), u64> =
        FxHashMap::default();
    let mut lines_map: FxHashMap<(NaiveDate, u32, Arc<str>), (u64, u64)> = FxHashMap::default();
    let mut tools_map: FxHashMap<(NaiveDate, Arc<str>, &'a str), u64> = FxHashMap::default();
    // 按日运行事件：[中断, API 错误, 上下文压缩, 拒绝回退, 含截图提问]
    let mut events_map: BTreeMap<NaiveDate, [u64; 5]> = BTreeMap::new();
    let mut session_days: FxHashSet<(NaiveDate, &'a str)> = FxHashSet::default();
    let mut activity: Vec<(i64, Arc<str>, &'a str)> = Vec::with_capacity(act_count);

    struct SessMeta {
        project: Arc<str>,
        start_ts: i64,
        prompts: u64,
    }
    let mut sessions: FxHashMap<&'a str, SessMeta> = FxHashMap::default();

    struct DedupUsage<'r> {
        file: &'r ClaudeFileData,
        session_id: &'r str,
        project: Option<Arc<str>>,
        ts_ms: i64,
        end_ts_ms: i64,
        req_start_ts_ms: Option<i64>,
        effort: &'static str,
        iterations: &'r [ClaudeIterRec],
    }
    impl DedupUsage<'_> {
        fn rank(&self) -> (u64, u64, usize) {
            iter_slice_rank(self.iterations)
        }
    }
    let usage_cap: usize = files.iter().map(|f| f.data.usages.len()).sum();
    let mut usage_dedup: FxHashMap<Key128, DedupUsage<'a>> =
        FxHashMap::with_capacity_and_hasher(usage_cap, Default::default());

    for file in files {
        let data = &file.data;

        // 按本文件原顺序预热会话首工作目录，保证拆分为列式数组后项目根归属完全不变
        for entry in &data.session_first_cwds {
            let sid = data.str_at(entry.session);
            if projects.session_roots.contains_key(sid) {
                continue;
            }
            if entry.require_unseen_uuid
                && entry.uuid.get().is_some_and(|u| seen_uuids.contains(&u))
            {
                continue;
            }
            let _ = projects.project(data.str_at(entry.cwd), sid);
        }

        for t in &data.titles {
            if first_seen(&mut seen_uuids, t.uuid) {
                let sid = data.str_at(t.session);
                if t.is_custom {
                    custom_titles.insert(sid, &t.title);
                } else {
                    titles.insert(sid, &t.title);
                }
            }
        }

        for s in &data.systems {
            if !first_seen(&mut seen_uuids, s.uuid) {
                continue;
            }
            if let Some(dt) = clock.local(s.ts_ms) {
                let e = events_map.entry(dt.date()).or_insert([0; 5]);
                match s.event {
                    ClaudeSystemEvent::ApiError => e[1] += 1,
                    ClaudeSystemEvent::CompactBoundary => e[2] += 1,
                    ClaudeSystemEvent::RefusalFallback => e[3] += 1,
                }
            }
        }

        for u in &data.user_events {
            if !first_seen(&mut seen_uuids, u.uuid) {
                continue;
            }
            let Some(dt) = clock.local(u.ts_ms) else {
                continue;
            };
            let day = dt.date();
            let ts_sec = u.ts_ms.div_euclid(1000);
            let sid = data.str_at(u.session);
            let project = projects.project(data.str_at(u.cwd), sid);
            activity.push((ts_sec, Arc::clone(&project), sid));

            let is_prompt = (u.flags & FLAG_PROMPT) != 0;
            let has_image = (u.flags & FLAG_IMAGE) != 0;
            let is_interrupt = (u.flags & FLAG_INTERRUPT) != 0;
            let entrypoint = ENTRY_LABELS
                .get(u.entry_idx as usize)
                .copied()
                .unwrap_or("其他");

            if is_prompt {
                *prompts_map
                    .entry((day, dt.hour(), Arc::clone(&project), entrypoint))
                    .or_insert(0) += 1;
                session_days.insert((day, sid));
                let info = sessions.entry(sid).or_insert_with(|| SessMeta {
                    project: Arc::clone(&project),
                    start_ts: ts_sec,
                    prompts: 0,
                });
                info.prompts += 1;
                info.start_ts = info.start_ts.min(ts_sec);
                if has_image {
                    events_map.entry(day).or_insert([0; 5])[4] += 1;
                }
            } else if is_interrupt {
                events_map.entry(day).or_insert([0; 5])[0] += 1;
            }

            if u.lines_added > 0 || u.lines_removed > 0 {
                let b = lines_map.entry((day, dt.hour(), project)).or_insert((0, 0));
                b.0 += u.lines_added;
                b.1 += u.lines_removed;
            }
        }

        for a in &data.activities {
            if !first_seen(&mut seen_uuids, a.uuid) {
                continue;
            }
            let sid = data.str_at(a.session);
            let project = projects.project(data.str_at(a.cwd), sid);
            activity.push((a.ts_sec, project, sid));
        }

        for b in &data.tool_batches {
            if !first_seen(&mut seen_uuids, b.uuid) {
                continue;
            }
            if b.cwd == NO_STR {
                continue;
            }
            let Some(dt) = clock.local(b.ts_ms) else {
                continue;
            };
            let sid = data.str_at(b.session);
            let project = projects.project(data.str_at(b.cwd), sid);
            let day = dt.date();
            let start = b.tool_start as usize;
            let end = start + b.tool_len as usize;
            for &tid in &data.tool_name_ids[start..end] {
                *tools_map
                    .entry((day, Arc::clone(&project), data.str_at(tid)))
                    .or_insert(0) += 1;
            }
            activity.push((b.ts_ms.div_euclid(1000), project, sid));
        }

        for rec in &data.usages {
            let sid = data.str_at(rec.session);
            let proj_opt = (rec.cwd != NO_STR).then(|| projects.project(data.str_at(rec.cwd), sid));
            let iter_start = rec.iter_start as usize;
            let iter_end = iter_start + rec.iter_len as usize;
            let req_start_ts_ms = (rec.req_start_ts_ms != NO_TS).then_some(rec.req_start_ts_ms);
            let effort = CLAUDE_EFFORTS
                .get(rec.effort_idx as usize)
                .copied()
                .unwrap_or("未记录");
            let cand = DedupUsage {
                file: data,
                session_id: sid,
                project: proj_opt,
                ts_ms: rec.ts_ms,
                end_ts_ms: rec.end_ts_ms,
                req_start_ts_ms,
                effort,
                iterations: &data.iters[iter_start..iter_end],
            };
            match usage_dedup.get_mut(&rec.dedup_key) {
                None => {
                    usage_dedup.insert(rec.dedup_key, cand);
                }
                Some(prev) => {
                    let merged_end = prev.end_ts_ms.max(rec.end_ts_ms);
                    let merged_start = prev.req_start_ts_ms.or(req_start_ts_ms);
                    let cr = cand.rank();
                    let pr = prev.rank();
                    let replace =
                        cr > pr || (cr == pr && prev.project.is_none() && cand.project.is_some());
                    if replace {
                        *prev = cand;
                    }
                    prev.end_ts_ms = merged_end;
                    prev.req_start_ts_ms = merged_start;
                }
            }
        }
    }

    let mut unpriced: BTreeMap<String, u64> = BTreeMap::new();
    let mut summary_builder = PlatformSummaryBuilder::new("claude", today);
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
    let mut usage_map: FxHashMap<(NaiveDate, u32, Arc<str>, Arc<str>), ClaudeUsageBucket> =
        FxHashMap::default();
    let mut effort_map: FxHashMap<(NaiveDate, Arc<str>, &'static str), u64> = FxHashMap::default();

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
    let mut session_usage: FxHashMap<&'a str, SessUsageAcc> = FxHashMap::default();

    let session_title = |sid: &str| -> String {
        let raw = custom_titles
            .get(sid)
            .or_else(|| titles.get(sid))
            .copied()
            .unwrap_or("");
        fallback_session_title(raw, sid)
    };
    let unrecorded_project: Arc<str> = Arc::from("未记录项目");
    let mut event_titles: FxHashMap<&'a str, Arc<str>> = FxHashMap::default();
    let mut short_projects: FxHashMap<Arc<str>, Arc<str>> = FxHashMap::default();
    let mut agg_pool = StrPool::default();

    for rec in usage_dedup.into_values() {
        let Some(end_dt) = clock.local(rec.end_ts_ms) else {
            continue;
        };
        let end_date = end_dt.date();
        let end_hour = end_dt.hour();
        let sid: &'a str = rec.session_id;

        let title = Arc::clone(
            event_titles
                .entry(sid)
                .or_insert_with(|| session_title(sid).into()),
        );
        let proj_raw = rec
            .project
            .clone()
            .or_else(|| projects.session_roots.get(sid).cloned())
            .unwrap_or_else(|| Arc::clone(&unrecorded_project));

        // 确保纯自动/无显式提问会话也纳入 sessions 列表与 session_days
        let ts_sec = rec.ts_ms.div_euclid(1000);
        session_days.insert((end_date, sid));
        let info = sessions.entry(sid).or_insert_with(|| SessMeta {
            project: Arc::clone(&proj_raw),
            start_ts: ts_sec,
            prompts: 0,
        });
        info.start_ts = info.start_ts.min(ts_sec);

        // 多轮服务端内部迭代（拒绝回退）无法按单次耗时拆分到各子迭代，仅对常规单迭代记录耗时
        let single_iter_e2e = if rec.iterations.len() == 1 {
            rec.req_start_ts_ms
                .filter(|&st| rec.end_ts_ms > st)
                .map(|st| (rec.end_ts_ms - st) as u64)
        } else {
            None
        };

        let proj_short = Arc::clone(
            short_projects
                .entry(Arc::clone(&proj_raw))
                .or_insert_with(|| shorten_home(Path::new(&*proj_raw), home).into()),
        );
        let session_arc = agg_pool.intern(sid);
        let effort = agg_pool.intern(rec.effort);

        for iter in rec.iterations {
            let model_str = rec.file.str_at(iter.model);
            let model_arc = agg_pool.intern(model_str);
            let cb = match pricing.claude_cost(
                model_str,
                iter.input,
                iter.cw_5m,
                iter.cw_1h,
                iter.cache_read,
                iter.output,
            ) {
                Some(b) => b,
                None => {
                    *unpriced.entry(model_str.to_string()).or_insert(0) += 1;
                    CostBreakdown::default()
                }
            };
            let cost = cb.total();

            summary_builder.push(UnifiedEvent {
                platform: "claude",
                requests: 1,
                session: Arc::clone(&session_arc),
                project: Arc::clone(&proj_short),
                session_title: Arc::clone(&title),
                ts_ms: rec.end_ts_ms,
                date: end_date,
                model: Arc::clone(&model_arc),
                effort: Arc::clone(&effort),
                input: iter.input,
                cache_read: iter.cache_read,
                cache_write: iter.cw_5m + iter.cw_1h,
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
                    end_date,
                    end_hour,
                    Arc::clone(&proj_raw),
                    Arc::clone(&model_arc),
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
                .entry((end_date, model_arc, rec.effort))
                .or_insert(0) += 1;

            let su = session_usage.entry(sid).or_default();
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
            .map(|k| k.0)
            .chain(usage_map.keys().map(|k| k.0))
            .chain(tools_map.keys().map(|k| k.0))
            .chain(events_map.keys().copied()),
    );

    let mut proj_score: FxHashMap<Arc<str>, u64> = FxHashMap::default();
    for ((_, _, proj, _), r) in &usage_map {
        *proj_score.entry(Arc::clone(proj)).or_insert(0) += r.inp + r.cw5 + r.cw1 + r.cr + r.out;
    }
    let mentioned = sessions
        .values()
        .map(|s| &s.project)
        .chain(prompts_map.keys().map(|k| &k.2))
        .chain(active_stats.by_slot.keys().map(|k| &k.2))
        .chain(lines_map.keys().map(|k| &k.2))
        .chain(tools_map.keys().map(|k| &k.1));
    for proj in mentioned {
        proj_score.entry(Arc::clone(proj)).or_insert(0);
    }
    let (projects_raw, proj_i) = build_ranked_index(proj_score);
    let projects_disp: Vec<String> = projects_raw
        .iter()
        .map(|p| shorten_home(Path::new(&**p), home))
        .collect();

    let mut model_tokens: FxHashMap<Arc<str>, u64> = FxHashMap::default();
    for ((_, _, _, m), row) in &usage_map {
        *model_tokens.entry(Arc::clone(m)).or_insert(0) +=
            row.inp + row.cw5 + row.cw1 + row.cr + row.out;
    }
    let (model_ids, model_i) = build_ranked_index(model_tokens);
    let models_disp: Vec<String> = model_ids
        .iter()
        .map(|m| pricing.claude_display(m))
        .collect();

    let mut tool_counts: FxHashMap<&'a str, u64> = FxHashMap::default();
    for ((_, _, t), cnt) in &tools_map {
        *tool_counts.entry(t).or_insert(0) += *cnt;
    }
    let (tools, tool_i) = build_ranked_index(tool_counts);

    let entry_order = ["桌面版", "终端版", "VS Code", "SDK", "其他"];
    let mut entries: Vec<&'static str> = prompts_map
        .keys()
        .map(|k| k.3)
        .collect::<FxHashSet<_>>()
        .into_iter()
        .collect();
    entries.sort_by_key(|e| {
        entry_order
            .iter()
            .position(|x| x == e)
            .unwrap_or(entry_order.len())
    });
    let entry_i: FxHashMap<&'static str, usize> =
        entries.iter().enumerate().map(|(i, e)| (*e, i)).collect();

    let mut session_ids: Vec<&'a str> = sessions.keys().copied().collect();
    session_ids.sort_by(|a, b| {
        sessions[a]
            .start_ts
            .cmp(&sessions[b].start_ts)
            .then_with(|| a.cmp(b))
    });
    let sess_i: FxHashMap<&'a str, usize> = session_ids
        .iter()
        .enumerate()
        .map(|(i, sid)| (*sid, i))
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
                day_offset(first_day, d),
                hr,
                *proj_i.get(&proj)?,
                *entry_i.get(ent)?,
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
                *proj_i.get(&proj)?,
                round2(mins),
            ))
        })
        .collect();

    let usage_rows = usage_map
        .into_iter()
        .filter_map(|((d, hr, proj, m), r)| {
            Some(ClaudeUsageRow(
                day_offset(first_day, d),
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
            Some((day_offset(first_day, d), hr, *proj_i.get(&proj)?, a, r))
        })
        .collect();

    let tool_rows = tools_map
        .into_iter()
        .filter_map(|((d, proj, t), cnt)| {
            Some((
                day_offset(first_day, d),
                *proj_i.get(&proj)?,
                *tool_i.get(t)?,
                cnt,
            ))
        })
        .collect();

    let effort_rows = effort_map
        .into_iter()
        .filter_map(|((d, m, eff), cnt)| {
            Some((
                day_offset(first_day, d),
                *model_i.get(&m)?,
                eff_idx(eff),
                cnt,
            ))
        })
        .collect();

    let session_day_rows = session_days
        .into_iter()
        .filter_map(|(d, sid)| Some((day_offset(first_day, d), *sess_i.get(sid)?)))
        .collect();

    let event_rows = events_map
        .into_iter()
        .map(|(d, arr)| {
            (
                day_offset(first_day, d),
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
            let info = &sessions[sid];
            let dt = Local
                .timestamp_opt(info.start_ts, 0)
                .single()
                .unwrap_or_else(Local::now);
            let su = session_usage.get(sid);
            ClaudeSessionRow {
                proj_idx: proj_i[&info.project],
                day_idx: day_offset(first_day, dt.date_naive()),
                hour: dt.hour(),
                minute: dt.minute(),
                prompts: info.prompts,
                active_min: round1(*active_stats.by_session.get(sid).unwrap_or(&0.0)),
                reqs: su.map_or(0, |u| u.reqs),
                r#in: su.map_or(0, |u| u.inp),
                cw_5m: su.map_or(0, |u| u.cw5),
                cw_1h: su.map_or(0, |u| u.cw1),
                cr: su.map_or(0, |u| u.cr),
                out: su.map_or(0, |u| u.out),
                cost: round4(su.map_or(0.0, |u| u.cost)),
                id: sid.to_string(),
                title: session_title(sid),
            }
        })
        .collect();

    let detail = ClaudeDetail {
        first_day: first_day.format("%Y-%m-%d").to_string(),
        day_count: (today - first_day).num_days() + 1,
        projects: projects_disp,
        models: models_disp,
        tools: tools.into_iter().map(tool_display).collect(),
        entries: entries.into_iter().map(String::from).collect(),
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

    ClaudeAggregateResult {
        summary: summary_builder.finish(),
        detail: Arc::new(detail),
        unpriced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn verify_claude_resume_only_after_an_unchanged_complete_prefix() {
        let dir =
            std::env::temp_dir().join(format!("tokenbar_claude_append_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sess-append.jsonl");
        let mut prefix = String::from(
            r#"{"type":"api-request","id":"r1","timestamp":"2026-12-05T04:00:00.500Z"}"#,
        );
        prefix.push('\n');
        prefix.push_str(&" ".repeat(CHECKPOINT_MIN_BYTES as usize));
        prefix.push('\n');
        fs::write(&path, &prefix).unwrap();
        let sig = file_sig(&path).unwrap();
        let cold = parse_single_file(&path, sig.clone(), None).unwrap();
        let checkpointed = parse_single_file(&path, sig, Some(cold)).unwrap();
        let assistant = r#"{"type":"assistant","requestRef":"r1","timestamp":"2026-12-05T04:00:05.000Z","message":{"model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":20}}}"#;
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "{assistant}").unwrap();
        drop(file);
        let sig = file_sig(&path).unwrap();
        let tail = parse_file_update(&path, &sig, Some(&checkpointed)).unwrap();
        assert!(tail.resumed);
        let resumed = parse_single_file(&path, sig, Some(checkpointed)).unwrap();
        let start = |data: &ClaudeFileData| {
            let ts = data.usages[0].req_start_ts_ms;
            assert_ne!(ts, NO_TS);
            ts
        };
        assert_eq!(start(&resumed.data), 1_796_443_200_500);

        let rewritten = prefix.replace("00.500Z", "00.600Z");
        fs::write(&path, format!("{rewritten}{assistant}\n\n")).unwrap();
        let sig = file_sig(&path).unwrap();
        let rebuilt = parse_file_update(&path, &sig, Some(&resumed)).unwrap();
        assert!(!rebuilt.resumed);
        assert_eq!(start(&rebuilt.data), 1_796_443_200_600);

        fs::write(
            &path,
            format!("{prefix}{}", &assistant[..assistant.len() - 2]),
        )
        .unwrap();
        let sig = file_sig(&path).unwrap();
        let incomplete = parse_single_file(&path, sig, Some(resumed)).unwrap();
        assert!(incomplete.data.usages.is_empty());
        assert!(incomplete.checkpoint.is_none());
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "}}}}").unwrap();
        drop(file);
        let sig = file_sig(&path).unwrap();
        let complete = parse_single_file(&path, sig, Some(incomplete)).unwrap();
        assert_eq!(start(&complete.data), 1_796_443_200_500);
        let cached_sig = complete.sig.clone();
        let mut short_read = cached_sig.clone();
        short_read.size += 8;
        let retained = parse_single_file(&path, short_read, Some(complete)).unwrap();
        assert_eq!(retained.sig, cached_sig);
        assert_eq!(start(&retained.data), 1_796_443_200_500);
        let _ = fs::remove_dir_all(&dir);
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

        let parsed = parse_single_file(&path, file_sig(&path).unwrap(), None).unwrap();
        let _ = fs::remove_dir_all(&dir);
        let data = &parsed.data;
        assert_eq!(data.titles.len(), 1);
        assert!(!data.titles[0].is_custom);
        assert_eq!(&*data.titles[0].title, "修复登录");

        let users: Vec<(bool, bool, bool, u64, u64)> = data
            .user_events
            .iter()
            .map(|u| {
                (
                    (u.flags & FLAG_PROMPT) != 0,
                    (u.flags & FLAG_IMAGE) != 0,
                    (u.flags & FLAG_INTERRUPT) != 0,
                    u.lines_added,
                    u.lines_removed,
                )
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

        // <synthetic> 占位回复不产生用量，因此仅保留 2 条用量记录
        assert_eq!(data.usages.len(), 2);
        let t0 = 1_796_443_200_000;

        // 优先匹配 api-request 的发起时刻；仅有 cache_creation 总量时计入 5 分钟缓存写
        let u0 = &data.usages[0];
        assert_eq!(u0.req_start_ts_ms, t0 + 500);
        assert_eq!(u0.dedup_key.as_u128(), key128("req1|m1"));
        assert_eq!(CLAUDE_EFFORTS[u0.effort_idx as usize], "high");
        let iters0 =
            &data.iters[u0.iter_start as usize..(u0.iter_start as usize + u0.iter_len as usize)];
        assert_eq!(iters0.len(), 1);
        assert_eq!((iters0[0].cw_5m, iters0[0].cw_1h), (40, 0));
        assert_eq!(data.tool_batches.len(), 1);
        let tb = &data.tool_batches[0];
        let tools: Vec<&str> = data.tool_name_ids
            [tb.tool_start as usize..(tb.tool_start + tb.tool_len) as usize]
            .iter()
            .map(|&id| data.str_at(id))
            .collect();
        assert_eq!(tools, ["Edit"]);

        // 无 requestRef 时回退到最近一次用户输入；多轮迭代逐项记录，缺省模型沿用消息模型
        let u1 = &data.usages[1];
        assert_eq!(u1.req_start_ts_ms, t0 + 30_000);
        assert_eq!(CLAUDE_EFFORTS[u1.effort_idx as usize], "未记录");
        let iters1 =
            &data.iters[u1.iter_start as usize..(u1.iter_start as usize + u1.iter_len as usize)];
        let models: Vec<&str> = iters1.iter().map(|it| data.str_at(it.model)).collect();
        assert_eq!(models, ["claude-opus-5-5", "claude-sonnet-5-5"]);
    }
}
