use crate::collectors::common::home_dir;
use crate::collectors::RefreshScope;
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const DEBOUNCE_DELAY: Duration = Duration::from_millis(450);
/// 高频流式写入时的最大等待上限，避免防抖被持续推迟
const MAX_DEBOUNCE_WAIT: Duration = Duration::from_millis(1500);
const HOUSEKEEPING_INTERVAL: Duration = Duration::from_secs(30);

/// 后台监听本机七家 AI 工具的日志目录，合并 450ms 内的密集写入后回调刷新
pub fn start_watcher<F>(on_change: F)
where
    F: Fn(RefreshScope) + Send + 'static,
{
    thread::spawn(move || {
        let Some(home) = home_dir() else {
            return;
        };
        let watch_targets: Vec<(PathBuf, &'static str)> = vec![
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
            (home.join(".kimi-code/sessions"), "kimi"),
            (home.join(".minimax/v2/sqlite"), "minimax"),
        ];

        let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
        let Ok(mut watcher) = RecommendedWatcher::new(
            move |res| {
                let _ = tx.send(res);
            },
            Config::default(),
        ) else {
            return;
        };

        let mut watched: HashSet<PathBuf> = HashSet::new();
        for (dir, _) in &watch_targets {
            if dir.exists() && watcher.watch(dir, RecursiveMode::Recursive).is_ok() {
                watched.insert(dir.clone());
            }
        }

        let mut pending: BTreeSet<String> = BTreeSet::new();
        let mut first_event_at: Option<Instant> = None;
        let mut last_event_at: Option<Instant> = None;
        let mut last_housekeeping_at = Instant::now();
        let mut last_day = chrono::Local::now().date_naive();

        loop {
            let timeout = if last_event_at.is_some() {
                Duration::from_millis(120)
            } else {
                HOUSEKEEPING_INTERVAL
            };

            match rx.recv_timeout(timeout) {
                Ok(Ok(ev)) => {
                    let now = Instant::now();
                    for p in &ev.paths {
                        let s = p.to_string_lossy();
                        if !(s.ends_with(".db")
                            || s.ends_with(".db-wal")
                            || s.ends_with(".db-shm")
                            || s.ends_with(".sqlite")
                            || s.ends_with(".sqlite-wal")
                            || s.ends_with(".sqlite-shm")
                            || s.ends_with(".jsonl")
                            || s.ends_with(".jsonl.zst")
                            || s.ends_with(".jsonl.zstd"))
                        {
                            continue;
                        }
                        for (dir, plat) in &watch_targets {
                            if p.starts_with(dir) {
                                pending.insert((*plat).to_string());
                                first_event_at.get_or_insert(now);
                                last_event_at = Some(now);
                                break;
                            }
                        }
                    }
                }
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }

            // 按 30 秒独立节流巡检新出现的工具目录与自然日切换，不受 120ms 防抖唤醒频率影响
            if last_housekeeping_at.elapsed() >= HOUSEKEEPING_INTERVAL {
                last_housekeeping_at = Instant::now();
                let mut newly_attached: BTreeSet<String> = BTreeSet::new();
                for (dir, plat) in &watch_targets {
                    if !watched.contains(dir)
                        && dir.exists()
                        && watcher.watch(dir, RecursiveMode::Recursive).is_ok()
                    {
                        watched.insert(dir.clone());
                        newly_attached.insert((*plat).to_string());
                    }
                }

                let now_day = chrono::Local::now().date_naive();
                if now_day != last_day {
                    last_day = now_day;
                    pending.clear();
                    first_event_at = None;
                    last_event_at = None;
                    on_change(RefreshScope::DayRollover);
                    continue;
                }
                if !newly_attached.is_empty() {
                    on_change(RefreshScope::Platforms(
                        newly_attached.into_iter().collect(),
                    ));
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
                    on_change(RefreshScope::Platforms(platforms));
                }
            }
        }
    });
}
