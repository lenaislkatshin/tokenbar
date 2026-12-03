use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// 后台监听本机五家 AI 工具的日志目录，合并 450ms 内的密集写入后回调刷新
pub fn start_watcher<F>(on_change: F)
where
    F: Fn(Vec<String>) + Send + 'static,
{
    thread::spawn(move || {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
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

        let debounce = Duration::from_millis(450);
        let mut pending: BTreeSet<String> = BTreeSet::new();
        let mut last_event_at: Option<Instant> = None;
        let mut last_day = chrono::Local::now().date_naive();

        loop {
            let timeout = if last_event_at.is_some() {
                Duration::from_millis(120)
            } else {
                Duration::from_secs(30)
            };

            match rx.recv_timeout(timeout) {
                Ok(Ok(ev)) => {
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
                                last_event_at = Some(Instant::now());
                                break;
                            }
                        }
                    }
                }
                Ok(Err(_)) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // 定期检查启动时尚未创建的工具目录，首次出现时自动接入监听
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
                        newly_attached.insert("day_rollover".into());
                    }
                    if !newly_attached.is_empty() {
                        on_change(newly_attached.into_iter().collect());
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }

            if let Some(t) = last_event_at {
                if t.elapsed() >= debounce && !pending.is_empty() {
                    let platforms: Vec<String> = pending.iter().cloned().collect();
                    pending.clear();
                    last_event_at = None;
                    on_change(platforms);
                }
            }
        }
    });
}
