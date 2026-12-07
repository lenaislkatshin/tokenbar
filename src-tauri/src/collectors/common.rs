use chrono::{Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, ErrorKind};
use std::path::{Path, PathBuf};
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

#[derive(Debug, Clone, PartialEq, Eq)]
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

/// 读取普通或 zstd 压缩（`.zst` / `.zstd`）文本文件，读取或解压失败时返回 `None`
pub fn read_maybe_zstd_text(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    let raw = fs::read(path).ok()?;
    if name.ends_with(".zstd") || name.ends_with(".zst") {
        let decoded = zstd::stream::decode_all(Cursor::new(raw)).ok()?;
        Some(String::from_utf8_lossy(&decoded).into_owned())
    } else {
        Some(String::from_utf8_lossy(&raw).into_owned())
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

/// 优先标准只读打开并等待 500ms 写锁，避免过早降级 immutable 漏读 WAL 最新数据；两条路径均需通过探针查询
pub fn open_sqlite_readonly(db_path: &Path, probe_sql: &str) -> Option<ReadonlyDb> {
    let probe = |c: Connection| -> Option<Connection> {
        let _ = c.busy_timeout(Duration::from_millis(500));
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

pub struct ActiveStats {
    pub by_slot: HashMap<(String, u32, String), f64>,
    pub by_session: HashMap<String, f64>,
}

/// 按全局时间线（并发去重）与单会话维度分别计算活跃分钟数
pub fn compute_active_minutes(activity: &mut [(i64, String, String)]) -> ActiveStats {
    activity.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut by_slot: HashMap<(String, u32, String), f64> = HashMap::new();
    let mut by_session: HashMap<String, f64> = HashMap::new();
    let mut last_in_sess: HashMap<&str, i64> = HashMap::new();

    for w in activity.windows(2) {
        let gap = w[1].0 - w[0].0;
        if (0..=IDLE_GAP_SECS).contains(&gap) {
            if let Some(dt0) = Local.timestamp_opt(w[0].0, 0).single() {
                let key = (
                    dt0.format("%Y-%m-%d").to_string(),
                    dt0.hour(),
                    w[1].1.clone(),
                );
                *by_slot.entry(key).or_insert(0.0) += gap as f64 / 60.0;
            }
        }
    }
    for (ts, _, sid) in activity.iter() {
        if let Some(prev) = last_in_sess.get(sid.as_str()) {
            let gap = ts - prev;
            if (0..=IDLE_GAP_SECS).contains(&gap) {
                *by_session.entry(sid.clone()).or_insert(0.0) += gap as f64 / 60.0;
            }
        }
        last_in_sess.insert(sid.as_str(), *ts);
    }

    ActiveStats {
        by_slot,
        by_session,
    }
}

pub fn find_first_day<'a>(today: NaiveDate, days: impl Iterator<Item = &'a str>) -> NaiveDate {
    let mut first = today;
    for d in days {
        if let Ok(nd) = NaiveDate::parse_from_str(d, "%Y-%m-%d") {
            if nd < first {
                first = nd;
            }
        }
    }
    first
}

pub fn day_offset(first_day: NaiveDate, date_str: &str) -> i64 {
    NaiveDate::parse_from_str(date_str, "%Y-%m-%d")
        .map(|nd| (nd - first_day).num_days())
        .unwrap_or(0)
}

/// 按分值降序、名称字典序稳定排序，返回去重列表与索引映射
pub fn build_ranked_index(scores: HashMap<String, u64>) -> (Vec<String>, HashMap<String, usize>) {
    let mut items: Vec<(String, u64)> = scores.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let list: Vec<String> = items.into_iter().map(|(k, _)| k).collect();
    let idx = list
        .iter()
        .enumerate()
        .map(|(i, k)| (k.clone(), i))
        .collect();
    (list, idx)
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
        let mut scores = HashMap::new();
        scores.insert("b".into(), 100);
        scores.insert("a".into(), 100);
        scores.insert("c".into(), 200);
        let (list, idx) = build_ranked_index(scores);
        assert_eq!(list, vec!["c", "a", "b"]);
        assert_eq!(idx["a"], 1);

        // compute_active_minutes 过滤 >600s 间隔
        let mut activity = vec![
            (1_700_000_000, "~/p".into(), "s1".into()),
            (1_700_000_120, "~/p".into(), "s1".into()),
            (1_700_002_000, "~/p".into(), "s1".into()),
        ];
        let stats = compute_active_minutes(&mut activity);
        assert!((stats.by_session["s1"] - 2.0).abs() < 1e-6);
    }
}
