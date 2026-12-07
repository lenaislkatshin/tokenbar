use crate::collectors::common::home_dir;
use crate::collectors::RefreshScope;
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const DEBOUNCE_DELAY: Duration = Duration::from_millis(450);
/// 高频流式写入时的最大等待上限，避免防抖被持续推迟
const MAX_DEBOUNCE_WAIT: Duration = Duration::from_millis(1500);
const HOUSEKEEPING_INTERVAL: Duration = Duration::from_secs(30);
/// 与 `LiveTelemetry::rolling_24h` 的槽宽一致，跨槽时重新汇总让 24 小时窗口前移
const ROLLING_SLOT_SECS: i64 = 1800;

fn watch_targets(home: &Path) -> Vec<(PathBuf, &'static str)> {
    vec![
        (
            home.join(".gemini/antigravity/conversations"),
            "antigravity",
        ),
        (home.join(".gemini/antigravity/brain"), "antigravity"),
        (home.join(".codex/sessions"), "codex"),
        (home.join(".codex/archived_sessions"), "codex"),
        (home.join(".claude/projects"), "claude"),
        (home.join(".zcode/cli/db"), "zcode"),
        (home.join(".dsh/sessions"), "dsh"),
        (home.join(".grok/sessions"), "grok"),
        (home.join(".kimi-code/sessions"), "kimi"),
        (home.join(".minimax/v2/sqlite"), "minimax"),
    ]
}

fn is_usage_file(path: &Path) -> bool {
    let s = path.to_string_lossy();
    [
        ".db",
        ".db-wal",
        ".db-shm",
        ".sqlite",
        ".sqlite-wal",
        ".sqlite-shm",
        ".jsonl",
        ".jsonl.zst",
        ".jsonl.zstd",
        // Grok Build 在轮次结束时整体重写这两个会话文件
        "/usage.json",
        "/summary.json",
        // Kimi Code 会话元数据与延迟日志
        "/state.json",
        "/kimi-code.log",
    ]
    .iter()
    .any(|ext| s.ends_with(ext))
}

fn current_slot() -> i64 {
    chrono::Local::now()
        .timestamp()
        .div_euclid(ROLLING_SLOT_SECS)
}

/// 后台监听本机各 AI 工具的日志目录，合并 450ms 内的密集写入后回调刷新。
/// 跨日、跨时间槽与降级平台重读由 30 秒巡检触发，不依赖文件监听是否创建成功。
/// `stale_platforms` 在每次巡检时向引擎查询当前需重读的平台（如启动或手动刷新期间触发的 SQLite 降级读取）
pub fn start_watcher<F, S>(on_change: F, stale_platforms: S)
where
    F: Fn(RefreshScope) + Send + 'static,
    S: Fn() -> Vec<String> + Send + 'static,
{
    thread::spawn(move || {
        let watch_targets = home_dir()
            .map(|home| watch_targets(&home))
            .unwrap_or_default();

        let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
        let create_watcher = || {
            let tx = tx.clone();
            RecommendedWatcher::new(
                move |res| {
                    let _ = tx.send(res);
                },
                Config::default(),
            )
            .ok()
        };
        let mut watcher = create_watcher();
        let mut watched: HashSet<PathBuf> = HashSet::new();
        if let Some(w) = watcher.as_mut() {
            for (dir, _) in &watch_targets {
                if dir.exists() && w.watch(dir, RecursiveMode::Recursive).is_ok() {
                    watched.insert(dir.clone());
                }
            }
        }

        let mut pending: BTreeSet<String> = BTreeSet::new();
        let mut first_event_at: Option<Instant> = None;
        let mut last_event_at: Option<Instant> = None;
        let mut last_housekeeping_at = Instant::now();
        let mut last_day = chrono::Local::now().date_naive();
        let mut last_slot = current_slot();

        loop {
            let timeout = if last_event_at.is_some() {
                Duration::from_millis(120)
            } else {
                HOUSEKEEPING_INTERVAL
            };

            // 线程自身持有 tx，通道不会断开；监听器创建失败时这里退化为 30 秒定时器
            if let Ok(Ok(ev)) = rx.recv_timeout(timeout) {
                let now = Instant::now();
                for p in ev.paths.iter().filter(|p| is_usage_file(p)) {
                    if let Some((_, plat)) =
                        watch_targets.iter().find(|(dir, _)| p.starts_with(dir))
                    {
                        pending.insert((*plat).to_string());
                        first_event_at.get_or_insert(now);
                        last_event_at = Some(now);
                    }
                }
            }

            // 按 30 秒独立节流巡检监听器、新出现的工具目录、自然日与时间槽切换，不受 120ms 防抖唤醒频率影响
            if last_housekeeping_at.elapsed() >= HOUSEKEEPING_INTERVAL {
                last_housekeeping_at = Instant::now();
                if watcher.is_none() {
                    watcher = create_watcher();
                }
                let mut newly_attached: BTreeSet<String> = BTreeSet::new();
                if let Some(w) = watcher.as_mut() {
                    for (dir, plat) in &watch_targets {
                        if !watched.contains(dir)
                            && dir.exists()
                            && w.watch(dir, RecursiveMode::Recursive).is_ok()
                        {
                            watched.insert(dir.clone());
                            newly_attached.insert((*plat).to_string());
                        }
                    }
                }

                let now_day = chrono::Local::now().date_naive();
                let now_slot = current_slot();
                if now_day != last_day {
                    last_day = now_day;
                    last_slot = now_slot;
                    pending.clear();
                    first_event_at = None;
                    last_event_at = None;
                    on_change(RefreshScope::DayRollover);
                    continue;
                }
                let mut targets = newly_attached;
                targets.extend(stale_platforms());
                if !targets.is_empty() {
                    last_slot = now_slot;
                    on_change(RefreshScope::Platforms(targets.into_iter().collect()));
                } else if now_slot != last_slot {
                    last_slot = now_slot;
                    on_change(RefreshScope::SlotRollover);
                }
            }

            if let (Some(first), Some(last)) = (first_event_at, last_event_at) {
                let quiet_enough = last.elapsed() >= DEBOUNCE_DELAY;
                let max_wait_reached = first.elapsed() >= MAX_DEBOUNCE_WAIT;
                if (quiet_enough || max_wait_reached) && !pending.is_empty() {
                    let platforms: Vec<String> = pending.iter().cloned().collect();
                    pending.clear();
                    first_event_at = None;
                    last_event_at = None;
                    last_slot = current_slot();
                    on_change(RefreshScope::Platforms(platforms));
                }
            }
        }
    });
}
