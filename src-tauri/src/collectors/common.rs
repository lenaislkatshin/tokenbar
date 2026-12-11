use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike};
use rusqlite::{Connection, OpenFlags};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, ErrorKind};
use std::os::raw::c_int;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};
use std::time::{Duration, UNIX_EPOCH};
use walkdir::WalkDir;

/// 连续活动间隔上限（秒）：两事件相隔不超过 10 分钟计入活跃时长
pub const IDLE_GAP_SECS: i64 = 600;
/// 聚合统计输出速度的最低输出 Token 阈值（过滤极短响应的 RTT/Prefill 抖动）
pub const MIN_AGG_TPS_OUTPUT: u64 = 20;
/// 单条实时流水展示速度的最低输出 Token 阈值
pub const MIN_LIVE_TPS_OUTPUT: u64 = 5;
pub const MIN_DURATION_MS: u64 = 50;
pub const MAX_DURATION_MS: u64 = 600_000;
pub const MAX_TTFT_MS: u64 = 300_000;
pub const MAX_REASONABLE_TPS: f64 = 2000.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSig {
    pub mtime_ms: u128,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteFileSig {
    pub db_mtime_ms: u128,
    pub db_size: u64,
    pub wal_mtime_ms: u128,
    pub wal_size: u64,
}

impl SqliteFileSig {
    pub fn of(db_path: &Path) -> Self {
        let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
        let (db_mtime_ms, db_size) = file_meta_sig(db_path);
        let (wal_mtime_ms, wal_size) = file_meta_sig(&wal_path);
        Self {
            db_mtime_ms,
            db_size,
            wal_mtime_ms,
            wal_size,
        }
    }
}

pub fn home_dir() -> Option<PathBuf> {
    let raw = std::env::var_os("HOME")?;
    if raw.is_empty() {
        return None;
    }
    Some(PathBuf::from(raw))
}

pub fn file_meta_sig(path: &Path) -> (u128, u64) {
    file_sig(path).map_or((0, 0), |s| (s.mtime_ms, s.size))
}

pub fn file_sig(path: &Path) -> Option<FileSig> {
    let meta = fs::metadata(path).ok()?;
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Some(FileSig {
        mtime_ms,
        size: meta.len(),
    })
}

/// 列出目录项。目录不存在时返回空列表；其他 IO 错误返回 `None`，调用方据此保留原有缓存
pub fn read_dir_entries(dir: &Path) -> Option<Vec<fs::DirEntry>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut out = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => out.push(entry),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(out)
}

/// 递归列出 `root` 下 `max_depth` 层以内满足 `keep` 的普通文件，按路径排序。
/// 根目录或遍历中途的目录被删除视为正常；其他 IO 错误返回 `None`，调用方据此保留原有缓存
pub fn list_files(
    root: &Path,
    max_depth: usize,
    keep: impl Fn(&Path) -> bool,
) -> Option<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(root).max_depth(max_depth) {
        match entry {
            Ok(e) => {
                if e.file_type().is_file() && keep(e.path()) {
                    files.push(e.into_path());
                }
            }
            Err(e) if e.io_error().map(|io| io.kind()) == Some(ErrorKind::NotFound) => {}
            Err(_) => return None,
        }
    }
    files.sort();
    Some(files)
}

/// 将用户主目录下的路径缩写为 `~/...`，基于 Path 组件比较避免同前缀目录误匹配
pub fn shorten_home(path: &Path, home: &Path) -> String {
    if !home.as_os_str().is_empty() {
        if let Ok(rel) = path.strip_prefix(home) {
            return if rel.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", rel.to_string_lossy())
            };
        }
    }
    path.to_string_lossy().into_owned()
}

/// 向上查找最近的 Git 仓库根目录并缩写主目录路径，结果按 cwd 缓存
pub fn resolve_project_root(cwd: &str, home: &Path, cache: &mut HashMap<String, String>) -> String {
    if cwd.is_empty() {
        return "未记录项目".into();
    }
    if let Some(hit) = cache.get(cwd) {
        return hit.clone();
    }
    let resolved = find_git_root_path(Path::new(cwd), home);
    let display = shorten_home(&resolved, home);
    cache.insert(cwd.to_string(), display.clone());
    display
}

/// 向上查找最近的 Git 仓库根目录（返回完整路径，不缩写 `~`）
pub fn find_git_root_path(path: &Path, home: &Path) -> PathBuf {
    for candidate in path.ancestors() {
        if candidate == home || !candidate.starts_with(home) {
            break;
        }
        if candidate.join(".git").exists() {
            return candidate.to_path_buf();
        }
    }
    path.to_path_buf()
}

/// 逐行读取普通或 zstd 压缩（`.zst` / `.zstd`）的文本文件，边读边解压，不把整个文件载入内存。
/// 非 UTF-8 字节按替换字符解码，行尾的 `\n` 与 `\r\n` 均去除。打开失败返回 `None`；
/// 读取或解压中途出错时产出 `Err`，调用方据此放弃本次解析并保留旧缓存
pub fn read_text_lines(path: &Path) -> Option<TextLines<impl BufRead>> {
    let file = fs::File::open(path).ok()?;
    let name = path.file_name()?.to_string_lossy();
    let reader: Box<dyn BufRead> = if name.ends_with(".zstd") || name.ends_with(".zst") {
        let decoder = zstd::stream::read::Decoder::new(file).ok()?;
        Box::new(BufReader::with_capacity(READ_BUF_BYTES, decoder))
    } else {
        Box::new(BufReader::with_capacity(READ_BUF_BYTES, file))
    };
    Some(TextLines::new(reader))
}

pub(super) const READ_BUF_BYTES: usize = 64 * 1024;
/// 单行超过该上限（如含内嵌截图的 JSONL 行）后，下一行不再复用超大缓冲，避免多线程并发拉高峰值内存
const LINE_BUF_MAX_RETAIN: usize = 256 * 1024;

pub struct TextLines<R> {
    reader: R,
    buf: Vec<u8>,
}

impl<R: BufRead> TextLines<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            buf: Vec::new(),
        }
    }

    pub fn next_line(&mut self) -> io::Result<Option<Cow<'_, str>>> {
        if self.buf.capacity() > LINE_BUF_MAX_RETAIN {
            self.buf = Vec::new();
        } else {
            self.buf.clear();
        }
        if self.reader.read_until(b'\n', &mut self.buf)? == 0 {
            return Ok(None);
        }
        let line = self.buf.as_slice();
        let line = line
            .strip_suffix(b"\n")
            .map_or(line, |line| line.strip_suffix(b"\r").unwrap_or(line));
        Ok(Some(String::from_utf8_lossy(line)))
    }
}

/// 读取可能不存在的文本文件（非 UTF-8 字节按替换字符解码）。
/// 文件不存在返回 `Some(None)`；其他读取错误返回 `None`，调用方据此保留缓存并在稍后重试
pub fn read_text_if_exists(path: &Path) -> Option<Option<String>> {
    match fs::read(path) {
        Ok(raw) => Some(Some(String::from_utf8_lossy(&raw).into_owned())),
        Err(e) if e.kind() == ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

pub struct ReadonlyDb {
    pub conn: Connection,
    /// 通过 `immutable=1` 降级打开：不读取 WAL，可能缺少最新写入，调用方需在稍后重读
    pub degraded: bool,
}

/// SQLite 采集器解析结果的读取状态
pub trait DbReadState {
    /// 数据来自降级读取
    fn degraded(&self) -> bool;
    /// 标记为待重读，由下一次巡检重试
    fn mark_stale(&mut self);
}

/// 降级读取缺少 WAL 中的写入，不得覆盖已有的完整结果：此时保留完整结果并标记待重读，返回 `false`
pub fn should_replace_db_cache<T: DbReadState>(existing: Option<&mut T>, parsed: &T) -> bool {
    match existing {
        Some(old) if parsed.degraded() && !old.degraded() => {
            old.mark_stale();
            false
        }
        _ => true,
    }
}

/// SQLite URI 中 `%`、`?`、`#` 有特殊含义，路径里出现时需要转义
fn sqlite_uri(db_path: &Path) -> String {
    let escaped = db_path
        .to_string_lossy()
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    format!("file:{escaped}?mode=ro&immutable=1")
}

static SQLITE_ALLOC_INIT: Once = Once::new();

unsafe extern "C" fn mi_sqlite_malloc(size: c_int) -> *mut c_void {
    if size <= 0 {
        return std::ptr::null_mut();
    }
    libmimalloc_sys::mi_malloc_aligned(size as usize, 8)
}

unsafe extern "C" fn mi_sqlite_free(ptr: *mut c_void) {
    libmimalloc_sys::mi_free(ptr);
}

unsafe extern "C" fn mi_sqlite_realloc(ptr: *mut c_void, size: c_int) -> *mut c_void {
    if size <= 0 {
        libmimalloc_sys::mi_free(ptr);
        return std::ptr::null_mut();
    }
    libmimalloc_sys::mi_realloc_aligned(ptr, size as usize, 8)
}

unsafe extern "C" fn mi_sqlite_size(ptr: *mut c_void) -> c_int {
    if ptr.is_null() {
        return 0;
    }
    libmimalloc_sys::mi_usable_size(ptr).min(c_int::MAX as usize) as c_int
}

unsafe extern "C" fn mi_sqlite_roundup(size: c_int) -> c_int {
    if size <= 0 {
        0
    } else {
        (size + 7) & !7
    }
}

unsafe extern "C" fn mi_sqlite_init(_: *mut c_void) -> c_int {
    0
}

unsafe extern "C" fn mi_sqlite_shutdown(_: *mut c_void) {}

/// 在首次打开任何 SQLite 连接前，将 SQLite 内部分配器切换到 mimalloc，
/// 避免读取大型 BLOB 与页缓存后在 macOS 系统分配区留下无法回收的 `Malloc Large (empty)`
pub fn init_sqlite_allocator() {
    SQLITE_ALLOC_INIT.call_once(|| {
        let methods = rusqlite::ffi::sqlite3_mem_methods {
            xMalloc: Some(mi_sqlite_malloc),
            xFree: Some(mi_sqlite_free),
            xRealloc: Some(mi_sqlite_realloc),
            xSize: Some(mi_sqlite_size),
            xRoundup: Some(mi_sqlite_roundup),
            xInit: Some(mi_sqlite_init),
            xShutdown: Some(mi_sqlite_shutdown),
            pAppData: std::ptr::null_mut(),
        };
        // SAFETY: 按 SQLite 文档要求在初始化前注册自定义内存方法；若测试中已初始化则安全忽略返回码
        unsafe {
            let _ = rusqlite::ffi::sqlite3_config(
                rusqlite::ffi::SQLITE_CONFIG_MALLOC,
                &methods as *const rusqlite::ffi::sqlite3_mem_methods,
            );
        }
    });
}

/// 优先标准只读打开并等待 500ms 写锁，避免过早降级 immutable 漏读 WAL 最新数据；两条路径均需通过探针查询
pub fn open_sqlite_readonly(db_path: &Path, probe_sql: &str) -> Option<ReadonlyDb> {
    init_sqlite_allocator();
    let probe = |c: Connection| -> Option<Connection> {
        let _ = c.busy_timeout(Duration::from_millis(500));
        let _ = c.execute_batch("PRAGMA cache_size = -512;");
        if c.query_row(probe_sql, [], |r| r.get::<_, i64>(0)).is_ok() {
            Some(c)
        } else {
            None
        }
    };
    let live = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
    .and_then(probe);
    if let Some(conn) = live {
        return Some(ReadonlyDb {
            conn,
            degraded: false,
        });
    }
    Connection::open_with_flags(
        sqlite_uri(db_path),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
    .and_then(probe)
    .map(|conn| ReadonlyDb {
        conn,
        degraded: true,
    })
}

pub struct ActiveStats<P, S> {
    pub by_slot: FxHashMap<(NaiveDate, u32, P), f64>,
    pub by_session: FxHashMap<S, f64>,
}

/// 按全局时间线（并发去重）与单会话维度分别计算活跃分钟数。
/// `activity` 为（秒级时间戳，项目，会话），同一秒的记录按项目排序，保证归属稳定
pub fn compute_active_minutes<P, S>(activity: &mut [(i64, P, S)]) -> ActiveStats<P, S>
where
    P: Ord + Hash + Clone,
    S: Eq + Hash + Clone,
{
    activity.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut by_slot: FxHashMap<(NaiveDate, u32, P), f64> = FxHashMap::default();
    let mut by_session: FxHashMap<S, f64> = FxHashMap::default();
    let mut last_in_sess: FxHashMap<&S, i64> = FxHashMap::default();
    let mut clock = LocalClock::default();

    for w in activity.windows(2) {
        let gap = w[1].0 - w[0].0;
        if (0..=IDLE_GAP_SECS).contains(&gap) {
            if let Some(dt0) = clock.local(w[0].0 * 1000) {
                let key = (dt0.date(), dt0.hour(), w[1].1.clone());
                *by_slot.entry(key).or_insert(0.0) += gap as f64 / 60.0;
            }
        }
    }
    for (ts, _, sid) in activity.iter() {
        if let Some(prev) = last_in_sess.insert(sid, *ts) {
            let gap = ts - prev;
            if (0..=IDLE_GAP_SECS).contains(&gap) {
                *by_session.entry(sid.clone()).or_insert(0.0) += gap as f64 / 60.0;
            }
        }
    }

    ActiveStats {
        by_slot,
        by_session,
    }
}

pub fn find_first_day(today: NaiveDate, days: impl Iterator<Item = NaiveDate>) -> NaiveDate {
    days.fold(today, NaiveDate::min)
}

pub fn day_offset(first_day: NaiveDate, date: NaiveDate) -> i64 {
    (date - first_day).num_days()
}

/// 毫秒时间戳转本地时间，按 15 分钟 UTC 区间缓存时区偏移。
/// 现行时区的偏移量与切换时刻都是 15 分钟的整数倍，同一区间内偏移不变；
/// 采集器按时间顺序逐条换算，命中缓存时免去时区规则查询
#[derive(Default)]
pub struct LocalClock {
    cached: Option<(i64, FixedOffset)>,
}

impl LocalClock {
    const BUCKET_MS: i64 = 15 * 60 * 1000;

    pub fn local(&mut self, ts_ms: i64) -> Option<NaiveDateTime> {
        let bucket = ts_ms.div_euclid(Self::BUCKET_MS);
        let offset = match self.cached {
            Some((b, off)) if b == bucket => off,
            _ => {
                let off = *Local.timestamp_millis_opt(ts_ms).single()?.offset();
                self.cached = Some((bucket, off));
                off
            }
        };
        DateTime::from_timestamp_millis(ts_ms).map(|utc| utc.naive_utc() + offset)
    }
}

/// 按分值降序、名称字典序稳定排序，返回去重列表与索引映射
pub fn build_ranked_index<K, H>(scores: HashMap<K, u64, H>) -> (Vec<K>, FxHashMap<K, usize>)
where
    K: Ord + Hash + Clone,
{
    let mut items: Vec<(K, u64)> = scores.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let list: Vec<K> = items.into_iter().map(|(k, _)| k).collect();
    let idx = list
        .iter()
        .enumerate()
        .map(|(i, k)| (k.clone(), i))
        .collect();
    (list, idx)
}

/// 字符串驻留池：相同内容共享同一份 `Arc<str>`，缓存中大量重复的会话 ID、目录与模型名只占一份内存
#[derive(Default)]
pub struct StrPool(HashSet<Arc<str>>);

impl StrPool {
    pub fn intern(&mut self, s: &str) -> Arc<str> {
        if let Some(hit) = self.0.get(s) {
            return Arc::clone(hit);
        }
        let interned: Arc<str> = Arc::from(s);
        self.0.insert(Arc::clone(&interned));
        interned
    }
}

/// 把 uuid、请求 ID 等去重键压缩为 128 位哈希，缓存中不再逐条保存原文。
/// 两个 64 位 SipHash 分别加不同前缀拼接，数十万条记录的碰撞概率可以忽略
pub fn key128(s: &str) -> u128 {
    let half = |salt: u8| {
        let mut h = DefaultHasher::new();
        salt.hash(&mut h);
        s.hash(&mut h);
        h.finish()
    };
    (u128::from(half(0)) << 64) | u128::from(half(1))
}

/// 8 字节对齐的 128 位去重键，避免原生 `u128` 的 16 字节对齐在紧凑记录中引入填充空洞
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Key128([u64; 2]);

impl Key128 {
    pub fn from_u128(v: u128) -> Self {
        Self([(v >> 64) as u64, v as u64])
    }

    pub fn hash_str(s: &str) -> Self {
        Self::from_u128(key128(s))
    }

    pub fn as_u128(self) -> u128 {
        (u128::from(self.0[0]) << 64) | u128::from(self.0[1])
    }
}

/// 可选 128 位去重键（16 字节、8 字节对齐，全零表示空），替代占 32 字节的 `Option<u128>`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct OptKey128([u64; 2]);

impl OptKey128 {
    pub const NONE: Self = Self([0, 0]);

    pub fn hash_str(s: &str) -> Self {
        let raw = key128(s);
        let non_zero = if raw == 0 { 1 } else { raw };
        Self([(non_zero >> 64) as u64, non_zero as u64])
    }

    pub fn get(self) -> Option<u128> {
        if self.0 == [0, 0] {
            None
        } else {
            Some((u128::from(self.0[0]) << 64) | u128::from(self.0[1]))
        }
    }
}

/// 主动将分配器持有的空闲页归还操作系统，避免冷扫或聚合峰值后的空页长期计入常驻内存。
/// 同时在 rayon 线程池各工作线程触发 `mi_collect(true)`，释放并行解析留下的线程本地空闲段
pub fn release_unused_memory() {
    rayon::broadcast(|_| {
        // SAFETY: `mi_collect(true)` 线程安全且允许在任意线程调用
        unsafe {
            libmimalloc_sys::mi_collect(true);
        }
    });
    // SAFETY: 同步回收当前线程的空闲段与 OS 页
    unsafe {
        libmimalloc_sys::mi_collect(true);
    }
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: 传入 NULL 与 goal=0 是 macOS libmalloc 文档规定的系统分配区空闲页回收调用
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

/// 按次数最高、名称字典序最小稳定选取主导项，避免 HashMap 遍历随机性
pub fn top_key_stable(counts: &HashMap<String, u64>) -> Option<&str> {
    counts
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(k, _)| k.as_str())
}

pub fn fallback_session_title(title: &str, sid: &str) -> String {
    if title.is_empty() {
        sid.chars().take(12).collect()
    } else {
        title.to_string()
    }
}

/// 校验聚合用的端到端或纯解码速度样本，返回合法耗时（毫秒）
pub fn valid_agg_duration_ms(output: u64, dur_ms: Option<u64>) -> Option<u64> {
    let ms = dur_ms?;
    if output < MIN_AGG_TPS_OUTPUT || !(MIN_DURATION_MS..=MAX_DURATION_MS).contains(&ms) {
        return None;
    }
    let tps = (output as f64) * 1000.0 / (ms as f64);
    (tps <= MAX_REASONABLE_TPS).then_some(ms)
}

/// 校验聚合用的首字延迟（毫秒）
pub fn valid_ttft_ms(ttft_ms: Option<u64>) -> Option<u64> {
    let ms = ttft_ms?;
    (ms > 0 && ms <= MAX_TTFT_MS).then_some(ms)
}

/// 单条实时事件的速度换算（允许更短输出，便于观察实时吞吐）
pub fn calc_live_tps(output: u64, dur_ms: Option<u64>) -> Option<f64> {
    let ms = dur_ms?;
    if output < MIN_LIVE_TPS_OUTPUT || !(MIN_DURATION_MS..=MAX_DURATION_MS).contains(&ms) {
        return None;
    }
    let tps = (output as f64) * 1000.0 / (ms as f64);
    if tps <= MAX_REASONABLE_TPS {
        Some((tps * 10.0).round() / 10.0)
    } else {
        None
    }
}

pub fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn verify_listing_distinguishes_missing_dir_from_read_error() {
        let root = std::env::temp_dir().join(format!("tokenbar_listing_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let is_jsonl = |p: &Path| p.extension().and_then(|s| s.to_str()) == Some("jsonl");

        // 根目录不存在视为没有数据，而不是读取失败
        assert_eq!(list_files(&root, usize::MAX, is_jsonl), Some(Vec::new()));
        assert_eq!(read_dir_entries(&root).map(|v| v.len()), Some(0));

        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("z.jsonl"), "").unwrap();
        fs::write(root.join("a/b/x.jsonl"), "").unwrap();
        fs::write(root.join("a/skip.txt"), "").unwrap();
        assert_eq!(
            list_files(&root, usize::MAX, is_jsonl),
            Some(vec![root.join("a/b/x.jsonl"), root.join("z.jsonl")])
        );
        assert_eq!(
            list_files(&root, 1, is_jsonl),
            Some(vec![root.join("z.jsonl")])
        );

        // 子目录无权限读取属于读取失败，调用方据此保留缓存
        let locked = root.join("a");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let walked = list_files(&root, usize::MAX, is_jsonl);
        let entries = read_dir_entries(&locked).map(|v| v.len());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(walked, None);
        assert_eq!(entries, None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_sqlite_readonly_paths_with_uri_special_chars() {
        let root = std::env::temp_dir().join(format!("tokenbar_sqlite_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("a#b?c%d");
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("x.sqlite");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE t(v INTEGER); INSERT INTO t VALUES (1);")
            .unwrap();
        drop(conn);

        let opened = open_sqlite_readonly(&db_path, "SELECT count(*) FROM t").unwrap();
        assert!(!opened.degraded);

        // 降级路径的 URI 必须转义特殊字符，否则会打开错误的文件
        let immutable = Connection::open_with_flags(
            sqlite_uri(&db_path),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )
        .unwrap();
        let count: i64 = immutable
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_common_helpers_and_edge_cases() {
        // shorten_home 不应误匹配同前缀平级目录
        let home = Path::new("/Users/alice");
        assert_eq!(shorten_home(Path::new("/Users/alice"), home), "~");
        assert_eq!(shorten_home(Path::new("/Users/alice/proj"), home), "~/proj");
        assert_eq!(
            shorten_home(Path::new("/Users/alice2/proj"), home),
            "/Users/alice2/proj"
        );

        // top_key_stable 平票时按字典序稳定选出
        let mut counts = HashMap::new();
        counts.insert("model-b".into(), 5);
        counts.insert("model-a".into(), 5);
        assert_eq!(top_key_stable(&counts), Some("model-a"));

        // build_ranked_index 降序 + 字典序稳定
        let mut scores: HashMap<&str, u64> = HashMap::new();
        scores.insert("b", 100);
        scores.insert("a", 100);
        scores.insert("c", 200);
        let (list, idx) = build_ranked_index(scores);
        assert_eq!(list, vec!["c", "a", "b"]);
        assert_eq!(idx["a"], 1);

        // compute_active_minutes 过滤 >600s 间隔
        let mut activity = vec![
            (1_700_000_000, "~/p", "s1"),
            (1_700_000_120, "~/p", "s1"),
            (1_700_002_000, "~/p", "s1"),
        ];
        let stats = compute_active_minutes(&mut activity);
        assert!((stats.by_session["s1"] - 2.0).abs() < 1e-6);

        // key128 对相同输入稳定，不同输入区分
        assert_eq!(key128("req1|m1"), key128("req1|m1"));
        assert_ne!(key128("req1|m1"), key128("req1|m2"));
    }

    #[test]
    fn verify_local_clock_matches_timezone_rules() {
        // 覆盖一整年（含夏令时切换）的逐 7 分钟采样，缓存结果必须与逐条查询时区一致
        let mut clock = LocalClock::default();
        let start_ms: i64 = 1_767_225_600_000;
        for i in 0..(366 * 24 * 60 / 7) {
            let ts_ms = start_ms + i * 7 * 60 * 1000 + 12_345;
            let expected = Local
                .timestamp_millis_opt(ts_ms)
                .single()
                .unwrap()
                .naive_local();
            assert_eq!(clock.local(ts_ms), Some(expected), "ts_ms={ts_ms}");
        }
    }
}
