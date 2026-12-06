pub mod collectors;
pub mod models;
pub mod pricing;
pub mod watcher;

use collectors::{RefreshScope, UsageEngine};
use models::DashboardSnapshot;
use pricing::{AppPreferences, PricingTable, TrayMode};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};

const TRAY_ID: &str = "tokenbar-tray";
const EVENT_USAGE_UPDATED: &str = "usage-updated";

struct AppState {
    engine: Arc<Mutex<UsageEngine>>,
}

fn lock_engine(engine: &Mutex<UsageEngine>) -> MutexGuard<'_, UsageEngine> {
    engine.lock().unwrap_or_else(|e| e.into_inner())
}

fn publish_snapshot(app: &AppHandle, snap: &DashboardSnapshot) {
    update_tray(app, snap);
    let _ = app.emit(EVENT_USAGE_UPDATED, snap);
}

#[tauri::command]
async fn get_snapshot(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let (snap, initialized_now) = tauri::async_runtime::spawn_blocking(move || {
        let mut guard = lock_engine(&engine);
        if let Some(snap) = guard.last_snapshot.clone() {
            return (snap, false);
        }
        (guard.refresh(RefreshScope::All), true)
    })
    .await
    .map_err(|e| e.to_string())?;
    if initialized_now {
        update_tray(&app, &snap);
    }
    Ok(snap)
}

#[tauri::command]
async fn refresh_now(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        let mut guard = lock_engine(&engine);
        guard.refresh(RefreshScope::All)
    })
    .await
    .map_err(|e| e.to_string())?;
    publish_snapshot(&app, &snap);
    Ok(snap)
}

#[tauri::command]
async fn save_pricing(
    app: AppHandle,
    state: State<'_, AppState>,
    pricing: PricingTable,
) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        let clean = pricing.sanitized();
        clean.save()?;
        let mut guard = lock_engine(&engine);
        guard.pricing = clean;
        Ok::<_, String>(guard.refresh(RefreshScope::PricingChanged))
    })
    .await
    .map_err(|e| e.to_string())??;
    publish_snapshot(&app, &snap);
    Ok(snap)
}

#[tauri::command]
async fn reset_pricing(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        let default_table = PricingTable::default_table();
        default_table.save()?;
        let mut guard = lock_engine(&engine);
        guard.pricing = default_table;
        Ok::<_, String>(guard.refresh(RefreshScope::PricingChanged))
    })
    .await
    .map_err(|e| e.to_string())??;
    publish_snapshot(&app, &snap);
    Ok(snap)
}

/// 在同一把锁内完成偏好的读取、修改、落盘与内存更新，避免托盘菜单与设置抽屉并发保存时互相覆盖
fn update_preferences(
    engine: &Mutex<UsageEngine>,
    edit: impl FnOnce(&AppPreferences) -> AppPreferences,
    refresh_if_missing: bool,
) -> Result<(AppPreferences, Option<DashboardSnapshot>), String> {
    let mut guard = lock_engine(engine);
    let clean = edit(&guard.preferences).sanitized();
    clean.save()?;
    guard.preferences = clean.clone();
    let snap = if let Some(ref mut existing) = guard.last_snapshot {
        existing.preferences = clean.clone();
        Some(existing.clone())
    } else if refresh_if_missing {
        Some(guard.refresh(RefreshScope::All))
    } else {
        None
    };
    Ok((clean, snap))
}

#[tauri::command]
async fn save_preferences(
    app: AppHandle,
    state: State<'_, AppState>,
    preferences: AppPreferences,
) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        update_preferences(&engine, |_| preferences, true)?
            .1
            .ok_or_else(|| "快照初始化失败".to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    publish_snapshot(&app, &snap);
    Ok(snap)
}

fn format_tok(v: u64) -> String {
    if v >= 1_000_000_000 {
        format!("{:.2}B", v as f64 / 1e9)
    } else if v >= 1_000_000 {
        format!("{:.1}M", v as f64 / 1e6)
    } else if v >= 1_000 {
        format!("{:.1}K", v as f64 / 1e3)
    } else {
        v.to_string()
    }
}

fn format_usd(v: f64) -> String {
    let clean = if v.is_finite() && v > 0.0 { v } else { 0.0 };
    let total_cents = (clean * 100.0).round() as u64;
    let int_part = total_cents / 100;
    let frac = total_cents % 100;
    if int_part >= 1000 {
        let s = int_part.to_string();
        let mut out = String::new();
        for (i, ch) in s.chars().rev().enumerate() {
            if i > 0 && i % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }
        let rev: String = out.chars().rev().collect();
        format!("${}.{:02}", rev, frac)
    } else {
        format!("${}.{:02}", int_part, frac)
    }
}

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn enabled_today_rows(snap: &DashboardSnapshot) -> Vec<(&'static str, &'static str, u64, f64)> {
    let all = [
        (
            "antigravity",
            "stat_ag",
            "Antigravity",
            snap.live.today_tokens_by_platform.antigravity,
            snap.live.today_by_platform.antigravity,
        ),
        (
            "claude",
            "stat_cl",
            "Claude Code",
            snap.live.today_tokens_by_platform.claude,
            snap.live.today_by_platform.claude,
        ),
        (
            "codex",
            "stat_cx",
            "Codex",
            snap.live.today_tokens_by_platform.codex,
            snap.live.today_by_platform.codex,
        ),
        (
            "dsh",
            "stat_dsh",
            "DeepSeek",
            snap.live.today_tokens_by_platform.dsh,
            snap.live.today_by_platform.dsh,
        ),
        (
            "kimi",
            "stat_km",
            "Kimi Code",
            snap.live.today_tokens_by_platform.kimi,
            snap.live.today_by_platform.kimi,
        ),
        (
            "minimax",
            "stat_mm",
            "MiniMax Code",
            snap.live.today_tokens_by_platform.minimax,
            snap.live.today_by_platform.minimax,
        ),
        (
            "zcode",
            "stat_zc",
            "Zcode",
            snap.live.today_tokens_by_platform.zcode,
            snap.live.today_by_platform.zcode,
        ),
    ];
    all.into_iter()
        .filter(|(pid, ..)| snap.preferences.is_platform_enabled(pid))
        .map(|(_, id, name, tok, cost)| (id, name, tok, cost))
        .collect()
}

fn build_tray_menu(
    app: &AppHandle,
    snap: Option<&DashboardSnapshot>,
    mode_override: Option<TrayMode>,
) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "open", "打开主面板", true, Some("CmdOrCtrl+O"))?;
    let sep1 = PredefinedMenuItem::separator(app)?;

    let menu = Menu::new(app)?;
    menu.append(&open_item)?;
    menu.append(&sep1)?;

    let tray_mode = mode_override
        .or_else(|| snap.map(|s| s.preferences.tray_mode))
        .unwrap_or_default();

    if let Some(s) = snap {
        let rows = enabled_today_rows(s);
        let today_tok: u64 = rows.iter().map(|r| r.2).sum();
        let today_cost: f64 = rows.iter().map(|r| r.3).sum();
        let today_line = MenuItem::with_id(
            app,
            "stat_today",
            format!(
                "今日  {} · {}",
                format_tok(today_tok),
                format_usd(today_cost)
            ),
            false,
            None::<&str>,
        )?;
        menu.append(&today_line)?;

        for (id, name, tok, cost) in rows {
            let text = if tok > 0 {
                format!("  {}  {} · {}", name, format_tok(tok), format_usd(cost))
            } else {
                format!("  {}  0", name)
            };
            let line = MenuItem::with_id(app, id, text, false, None::<&str>)?;
            menu.append(&line)?;
        }
    } else {
        let loading = MenuItem::with_id(
            app,
            "stat_loading",
            "正在读取本地记录…",
            false,
            None::<&str>,
        )?;
        menu.append(&loading)?;
    }

    let sep2 = PredefinedMenuItem::separator(app)?;
    let toggle_today = CheckMenuItem::with_id(
        app,
        "tray_toggle_today",
        "顶栏显示今日 Token",
        true,
        tray_mode == TrayMode::Today,
        None::<&str>,
    )?;

    let sep3 = PredefinedMenuItem::separator(app)?;
    let refresh_item = MenuItem::with_id(app, "refresh", "立即刷新", true, Some("CmdOrCtrl+R"))?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 TokenBar", true, Some("CmdOrCtrl+Q"))?;

    menu.append(&sep2)?;
    menu.append(&toggle_today)?;
    menu.append(&sep3)?;
    menu.append(&refresh_item)?;
    menu.append(&quit_item)?;
    Ok(menu)
}

fn update_tray(app: &AppHandle, snap: &DashboardSnapshot) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let rows = enabled_today_rows(snap);
    let today_tok: u64 = rows.iter().map(|r| r.2).sum();
    let today_cost: f64 = rows.iter().map(|r| r.3).sum();
    let title = match snap.preferences.tray_mode {
        TrayMode::IconOnly => String::new(),
        TrayMode::Today => format!(" {}", format_tok(today_tok)),
    };
    let _ = tray.set_title(Some(title));
    let tooltip = format!(
        "TokenBar · 今日 {} ({})",
        format_tok(today_tok),
        format_usd(today_cost)
    );
    let _ = tray.set_tooltip(Some(tooltip));
    if let Ok(menu) = build_tray_menu(app, Some(snap), None) {
        let _ = tray.set_menu(Some(menu));
    }
}

fn update_tray_loading_mode(app: &AppHandle, mode: TrayMode) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let title = match mode {
        TrayMode::IconOnly => String::new(),
        TrayMode::Today => " ...".to_string(),
    };
    let _ = tray.set_title(Some(title));
    if let Ok(menu) = build_tray_menu(app, None, Some(mode)) {
        let _ = tray.set_menu(Some(menu));
    }
}

pub fn run() {
    let engine = Arc::new(Mutex::new(UsageEngine::new()));
    let state = AppState {
        engine: Arc::clone(&engine),
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            refresh_now,
            save_pricing,
            reset_pricing,
            save_preferences
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let initial_mode = lock_engine(&engine).preferences.tray_mode;

            // 构建 macOS 原生菜单栏常驻图标（使用 template 图标自动适配深浅顶栏）
            let tray_icon = Image::from_bytes(include_bytes!("../icons/tray-template.png"))?;
            let init_menu = build_tray_menu(&handle, None, Some(initial_mode))?;
            let init_title = match initial_mode {
                TrayMode::IconOnly => "",
                TrayMode::Today => " ...",
            };
            let engine_for_menu = Arc::clone(&engine);

            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon_templated(tray_icon)
                .title(init_title)
                .tooltip("TokenBar · 实时监听中")
                .menu(&init_menu)
                .show_menu_on_left_click(true)
                .on_menu_event(move |app_handle, event| {
                    let id = event.id.as_ref();
                    match id {
                        "open" => show_main_window(app_handle),
                        "refresh" => {
                            let eng = Arc::clone(&engine_for_menu);
                            let h = app_handle.clone();
                            std::thread::spawn(move || {
                                let snap = lock_engine(&eng).refresh(RefreshScope::All);
                                publish_snapshot(&h, &snap);
                            });
                        }
                        "tray_toggle_today" => {
                            let eng = Arc::clone(&engine_for_menu);
                            let h = app_handle.clone();
                            std::thread::spawn(move || {
                                let toggle = |p: &AppPreferences| AppPreferences {
                                    tray_mode: match p.tray_mode {
                                        TrayMode::Today => TrayMode::IconOnly,
                                        TrayMode::IconOnly => TrayMode::Today,
                                    },
                                    ..p.clone()
                                };
                                match update_preferences(&eng, toggle, false) {
                                    Ok((_, Some(snap))) => publish_snapshot(&h, &snap),
                                    Ok((prefs, None)) => {
                                        update_tray_loading_mode(&h, prefs.tray_mode)
                                    }
                                    Err(_) => {}
                                }
                            });
                        }
                        "quit" => {
                            app_handle.exit(0);
                        }
                        _ => {}
                    }
                })
                .build(app)?;

            // 后台线程执行首次冷扫描（若前端已触发则直接复用）并启动 FSEvents 实时监听
            let engine_boot = Arc::clone(&engine);
            let handle_boot = handle.clone();
            std::thread::spawn(move || {
                let snap = {
                    let mut guard = lock_engine(&engine_boot);
                    match guard.last_snapshot.clone() {
                        Some(existing) => existing,
                        None => guard.refresh(RefreshScope::All),
                    }
                };
                publish_snapshot(&handle_boot, &snap);

                let engine_watch = Arc::clone(&engine_boot);
                let handle_watch = handle_boot.clone();
                watcher::start_watcher(move |scope| {
                    let snap = lock_engine(&engine_watch).refresh(scope);
                    publish_snapshot(&handle_watch, &snap);
                });
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            // 关闭主窗口时隐藏到菜单栏常驻，而不是退出进程
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("构建 TokenBar 桌面应用失败");

    app.run(|app_handle, event| {
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen {
            has_visible_windows,
            ..
        } = event
        {
            if !has_visible_windows {
                show_main_window(app_handle);
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (app_handle, event);
    });
}

#[cfg(test)]
mod tests {
    use super::collectors::codex::parse_codex_text;
    use super::collectors::common::{
        build_ranked_index, compute_active_minutes, shorten_home, top_key_stable, FileSig,
    };
    use super::collectors::{RefreshScope, UsageEngine};
    use super::format_usd;
    use super::pricing::{is_deepseek_off_peak, AppPreferences, PricingTable, TrayMode};
    use chrono::{TimeZone, Utc};
    use std::collections::HashMap;
    use std::path::Path;
    use std::time::Instant;

    #[test]
    fn verify_format_usd_rounding() {
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(999.996), "$1,000.00");
        assert_eq!(format_usd(1000.996), "$1,001.00");
        assert_eq!(format_usd(1234567.894), "$1,234,567.89");
        assert_eq!(format_usd(-5.0), "$0.00");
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

    #[test]
    fn verify_codex_project_backfill_without_model() {
        let log = concat!(
            r#"{"timestamp":"2026-12-03T10:00:00Z","type":"token_usage_record","payload":{"usage":{"input_tokens":100,"output_tokens":50}}}"#,
            "\n",
            r#"{"timestamp":"2026-12-03T10:00:01Z","type":"session_meta","payload":{"cwd":"/Users/alice/work/app"}}"#,
            "\n"
        );
        let parsed = parse_codex_text(
            log,
            "sid-test".into(),
            FileSig {
                mtime_ms: 1,
                size: 10,
            },
            Path::new("/Users/alice"),
        );
        assert_eq!(parsed.token_events.len(), 1);
        assert_eq!(parsed.token_events[0].model, "unknown");
        assert_eq!(parsed.token_events[0].project, "~/work/app");
    }

    #[test]
    fn verify_codex_token_count_fallback_ignores_stale_snapshots() {
        let sig = FileSig {
            mtime_ms: 1,
            size: 10,
        };
        let home = Path::new("/Users/alice");

        // 1. 分页续传文件在额度超限时无模型输出，仅回显父会话历史 token_count，不应入账
        let failed_turn = concat!(
            r#"{"timestamp":"2026-12-05T19:24:44.042Z","type":"session_meta","payload":{"cwd":"/Users/alice/work/app","history_mode":"paginated"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-05T19:24:47.639Z","type":"turn_context","payload":{"model":"gpt-6.2-sol"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-05T19:24:47.643Z","type":"response_item","payload":{"type":"message","role":"user","content":[]}}"#,
            "\n",
            r#"{"timestamp":"2026-12-05T19:24:48.953Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":7289801},"last_token_usage":{"input_tokens":181470,"cached_input_tokens":181248,"output_tokens":1038,"reasoning_output_tokens":29}}}}"#,
            "\n"
        );
        let parsed_failed = parse_codex_text(failed_turn, "sid-failed".into(), sig.clone(), home);
        assert!(parsed_failed.token_events.is_empty());

        // 2. 启动时回显的历史 token_count 应仅更新基线 prev_total，后续同累计值中止也不重复入账
        let aborted_turn = concat!(
            r#"{"timestamp":"2026-11-18T06:25:46.952Z","type":"turn_context","payload":{"model":"codex-auto-review"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-18T06:25:46.953Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":360937},"last_token_usage":{"input_tokens":56093,"output_tokens":123}}}}"#,
            "\n",
            r#"{"timestamp":"2026-11-18T06:25:46.979Z","type":"event_msg","payload":{"type":"task_started"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-18T06:25:49.000Z","type":"response_item","payload":{"type":"reasoning"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-18T06:25:50.770Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":360937},"last_token_usage":{"input_tokens":56093,"output_tokens":123}}}}"#,
            "\n"
        );
        let parsed_aborted =
            parse_codex_text(aborted_turn, "sid-aborted".into(), sig.clone(), home);
        assert!(parsed_aborted.token_events.is_empty());

        // 3. 旧版日志中确有模型输出时的 token_count 仍正常记录并计算端到端耗时
        let legacy_valid = concat!(
            r#"{"timestamp":"2026-07-10T10:00:00.000Z","type":"turn_context","payload":{"model":"gpt-5.6-sol"}}"#,
            "\n",
            r#"{"timestamp":"2026-07-10T10:00:01.000Z","type":"event_msg","payload":{"type":"task_started"}}"#,
            "\n",
            r#"{"timestamp":"2026-07-10T10:00:04.500Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[]}}"#,
            "\n",
            r#"{"timestamp":"2026-07-10T10:00:04.600Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":500},"last_token_usage":{"input_tokens":300,"output_tokens":200}}}}"#,
            "\n"
        );
        let parsed_legacy = parse_codex_text(legacy_valid, "sid-legacy".into(), sig, home);
        assert_eq!(parsed_legacy.token_events.len(), 1);
        assert_eq!(parsed_legacy.token_events[0].output, 200);
        assert_eq!(parsed_legacy.token_events[0].e2e_ms, Some(3500));
    }

    #[test]
    fn verify_pricing_preferences_and_deepseek_off_peak() {
        let p_icon: AppPreferences = serde_json::from_str(r#"{"tray_mode":"icon_only"}"#).unwrap();
        assert_eq!(p_icon.tray_mode, TrayMode::IconOnly);
        assert_eq!(p_icon.enabled_platforms.len(), 7);
        // 兼容历史遗留 today_cost 配置，平稳回落至 Today
        let p_legacy = serde_json::from_str::<AppPreferences>(
            r#"{"tray_mode":"today_cost","enabled_platforms":["minimax","codex","invalid"]}"#,
        )
        .unwrap()
        .sanitized();
        assert_eq!(p_legacy.tray_mode, TrayMode::Today);
        assert_eq!(p_legacy.enabled_platforms, vec!["codex", "minimax"]);
        // 空列表回退为全启用，避免出现无平台可显示的空状态
        let p_empty = serde_json::from_str::<AppPreferences>(r#"{"enabled_platforms":[]}"#)
            .unwrap()
            .sanitized();
        assert_eq!(p_empty.enabled_platforms.len(), 7);

        let tbl = PricingTable::default_table();
        let carbon = tbl
            .antigravity_cost("Gemini 4 Carbon", 1_000_000, 1_000_000, 1_000_000)
            .unwrap();
        assert!((carbon.c_in - 4.0).abs() < 1e-9);
        assert!((carbon.c_cr - 0.20).abs() < 1e-9);
        assert!((carbon.c_out - 20.0).abs() < 1e-9);
        assert!((carbon.cache_saved - 3.80).abs() < 1e-9);

        // Antigravity 复用 Claude 单价表无需堆分配
        let ag_claude = tbl
            .antigravity_cost("Claude Opus 5.5", 1_000_000, 0, 0)
            .unwrap();
        assert!((ag_claude.c_in - 4.0).abs() < 1e-9);

        let gpt56 = tbl
            .openai_cost("gpt-5.6-sol", 100_000, 50_000, 0, 10_000)
            .unwrap();
        assert!(!gpt56.long_ctx);
        assert!((gpt56.c_in - 0.25).abs() < 1e-9);
        assert!((gpt56.c_cr - 0.025).abs() < 1e-9);
        assert!((gpt56.c_out - 0.30).abs() < 1e-9);

        // Claude 缓存写 1h 溢价应从净省费中扣除
        let cl_write = tbl
            .claude_cost("claude-opus-5-5", 0, 0, 1_000_000, 0, 0)
            .unwrap();
        assert!((cl_write.c_cw - 8.0).abs() < 1e-9);
        assert!((cl_write.cache_saved - (-4.0)).abs() < 1e-9);

        // DeepSeek UTC 2026-12-03（周四）02:00 为高峰，05:00 为非高峰，周六 02:00 为非高峰
        let peak_ms = Utc
            .with_ymd_and_hms(2026, 12, 3, 2, 0, 0)
            .unwrap()
            .timestamp_millis();
        let off_ms = Utc
            .with_ymd_and_hms(2026, 12, 3, 5, 0, 0)
            .unwrap()
            .timestamp_millis();
        let sat_ms = Utc
            .with_ymd_and_hms(2026, 12, 5, 2, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert!(!is_deepseek_off_peak(peak_ms));
        assert!(is_deepseek_off_peak(off_ms));
        assert!(is_deepseek_off_peak(sat_ms));

        let d_peak = tbl
            .deepseek_cost("deepseek-flash", peak_ms, 1_000_000, 0, 0, 1_000_000)
            .unwrap();
        let d_off = tbl
            .deepseek_cost("deepseek-flash", off_ms, 1_000_000, 0, 0, 1_000_000)
            .unwrap();
        assert!((d_peak.total() - 1.50).abs() < 1e-9);
        assert!((d_off.total() - 0.75).abs() < 1e-9);

        // Kimi K3.1 Pro：$2.00 输入 / $0.20 缓存读 / $10.00 输出
        let km = tbl
            .kimi_cost("kimi-k3.1-pro", peak_ms, 1_000_000, 1_000_000, 0, 1_000_000)
            .unwrap();
        assert!((km.c_in - 2.00).abs() < 1e-9);
        assert!((km.c_cr - 0.20).abs() < 1e-9);
        assert!((km.c_out - 10.00).abs() < 1e-9);
        assert!((km.cache_saved - 1.80).abs() < 1e-9);

        // MiniMax-M4：$0.80 输入 / $0.05 缓存读 / $3.10 输出
        let mm = tbl
            .minimax_cost("MiniMax-M4", peak_ms, 1_000_000, 1_000_000, 0, 1_000_000)
            .unwrap();
        assert!((mm.c_in - 0.80).abs() < 1e-9);
        assert!((mm.c_cr - 0.05).abs() < 1e-9);
        assert!((mm.c_out - 3.10).abs() < 1e-9);
        assert!((mm.cache_saved - 0.75).abs() < 1e-9);
    }

    #[test]
    fn verify_local_scan_consistency_and_speed() {
        let mut engine = UsageEngine::new();
        let t_cold = Instant::now();
        let snap1 = engine.refresh(RefreshScope::All);
        let cold_ms = t_cold.elapsed().as_millis();

        let ag_tot: f64 = snap1.summary.daily.iter().map(|r| r.antigravity.cost).sum();
        let cx_tot: f64 = snap1.summary.daily.iter().map(|r| r.codex.cost).sum();
        let cl_tot: f64 = snap1.summary.daily.iter().map(|r| r.claude.cost).sum();
        let zc_tot: f64 = snap1.summary.daily.iter().map(|r| r.zcode.cost).sum();
        let dsh_tot: f64 = snap1.summary.daily.iter().map(|r| r.dsh.cost).sum();
        let km_tot: f64 = snap1.summary.daily.iter().map(|r| r.kimi.cost).sum();
        let mm_tot: f64 = snap1.summary.daily.iter().map(|r| r.minimax.cost).sum();

        // 校验总览按日 Token 汇总与模型账单 all 以及七端专项页严格一致
        let daily_tok = |pick: fn(
            &super::models::SummaryDailyRow,
        ) -> &super::models::PlatformDayBucket|
         -> u64 {
            snap1
                .summary
                .daily
                .iter()
                .map(|r| pick(r).total_tokens())
                .sum()
        };
        let ag_tok_d = daily_tok(|r| &r.antigravity);
        let cx_tok_d = daily_tok(|r| &r.codex);
        let cl_tok_d = daily_tok(|r| &r.claude);
        let zc_tok_d = daily_tok(|r| &r.zcode);
        let dsh_tok_d = daily_tok(|r| &r.dsh);
        let km_tok_d = daily_tok(|r| &r.kimi);
        let mm_tok_d = daily_tok(|r| &r.minimax);

        let ag_tok_u: u64 = snap1
            .antigravity
            .usage
            .iter()
            .map(|u| u.total_tokens())
            .sum();
        let cx_tok_u: u64 = snap1.codex.usage.iter().map(|u| u.total_tokens()).sum();
        let cl_tok_u: u64 = snap1.claude.usage.iter().map(|u| u.total_tokens()).sum();
        let zc_tok_u: u64 = snap1.zcode.usage.iter().map(|u| u.total_tokens()).sum();
        let dsh_tok_u: u64 = snap1.dsh.usage.iter().map(|u| u.total_tokens()).sum();
        let km_tok_u: u64 = snap1.kimi.usage.iter().map(|u| u.total_tokens()).sum();
        let mm_tok_u: u64 = snap1.minimax.usage.iter().map(|u| u.total_tokens()).sum();

        assert_eq!(ag_tok_d, ag_tok_u, "AG daily vs detail tokens mismatch");
        assert_eq!(cx_tok_d, cx_tok_u, "CX daily vs detail tokens mismatch");
        assert_eq!(cl_tok_d, cl_tok_u, "CL daily vs detail tokens mismatch");
        assert_eq!(zc_tok_d, zc_tok_u, "ZC daily vs detail tokens mismatch");
        assert_eq!(dsh_tok_d, dsh_tok_u, "DSH daily vs detail tokens mismatch");
        assert_eq!(km_tok_d, km_tok_u, "KM daily vs detail tokens mismatch");
        assert_eq!(mm_tok_d, mm_tok_u, "MM daily vs detail tokens mismatch");

        let model_all_tok: u64 = snap1.summary.models["all"]
            .iter()
            .map(|m| m.r#in + m.cr + m.cw + m.out)
            .sum();
        assert_eq!(
            model_all_tok,
            ag_tok_d + cx_tok_d + cl_tok_d + zc_tok_d + dsh_tok_d + km_tok_d + mm_tok_d,
            "summary models[all] vs daily tokens mismatch"
        );

        // 校验七端速度分子分母在专项 usage 与总览 models[all] 之间严格一致
        let sum_model_tps = |plat: &str| -> (u64, u64) {
            snap1.summary.models["all"]
                .iter()
                .filter(|m| m.platform == plat)
                .fold((0, 0), |acc, m| (acc.0 + m.tps_out, acc.1 + m.tps_ms))
        };
        assert_eq!(
            sum_model_tps("antigravity"),
            snap1.antigravity.usage.iter().fold((0, 0), |a, u| {
                let s = u.tps_sample();
                (a.0 + s.0, a.1 + s.1)
            }),
            "AG tps mismatch"
        );
        assert_eq!(
            sum_model_tps("codex"),
            snap1.codex.usage.iter().fold((0, 0), |a, u| {
                let s = u.tps_sample();
                (a.0 + s.0, a.1 + s.1)
            }),
            "CX tps mismatch"
        );
        assert_eq!(
            sum_model_tps("claude"),
            snap1.claude.usage.iter().fold((0, 0), |a, u| {
                let s = u.tps_sample();
                (a.0 + s.0, a.1 + s.1)
            }),
            "CL tps mismatch"
        );
        assert_eq!(
            sum_model_tps("zcode"),
            snap1.zcode.usage.iter().fold((0, 0), |a, u| {
                let s = u.tps_sample();
                (a.0 + s.0, a.1 + s.1)
            }),
            "ZC tps mismatch"
        );
        assert_eq!(
            sum_model_tps("dsh"),
            snap1.dsh.usage.iter().fold((0, 0), |a, u| {
                let s = u.tps_sample();
                (a.0 + s.0, a.1 + s.1)
            }),
            "DSH tps mismatch"
        );
        assert_eq!(
            sum_model_tps("kimi"),
            snap1.kimi.usage.iter().fold((0, 0), |a, u| {
                let s = u.tps_sample();
                (a.0 + s.0, a.1 + s.1)
            }),
            "KM tps mismatch"
        );
        assert_eq!(
            sum_model_tps("minimax"),
            snap1.minimax.usage.iter().fold((0, 0), |a, u| {
                let s = u.tps_sample();
                (a.0 + s.0, a.1 + s.1)
            }),
            "MM tps mismatch"
        );

        let t_warm = Instant::now();
        let snap2 = engine.refresh(RefreshScope::All);
        let warm_ms = t_warm.elapsed().as_millis();

        // 时间槽切换只重新汇总，不重新扫描，Token 总量与上一次快照一致
        let snap_slot = engine.refresh(RefreshScope::SlotRollover);
        assert_eq!(
            snap_slot.summary.daily.len(),
            snap2.summary.daily.len(),
            "slot rollover changed day range"
        );
        assert_eq!(
            snap_slot.live.today_tokens, snap2.live.today_tokens,
            "slot rollover rescanned files"
        );

        println!(
            "[COLD {}ms | WARM {}ms] range={}..{} | AG=${:.2} | CL=${:.2} | CX=${:.2} | DSH=${:.2} ({} reqs) | KM=${:.2} ({} reqs) | MM=${:.2} ({} reqs) | ZC=${:.2} ({} reqs) | TOTAL=${:.2}",
            cold_ms,
            warm_ms,
            snap1.summary.range_start,
            snap1.summary.range_end,
            ag_tot,
            cl_tot,
            cx_tot,
            dsh_tot,
            snap1.dsh.usage.iter().map(|u| u.reqs()).sum::<u64>(),
            km_tot,
            snap1.kimi.usage.iter().map(|u| u.reqs()).sum::<u64>(),
            mm_tot,
            snap1.minimax.usage.iter().map(|u| u.reqs()).sum::<u64>(),
            zc_tot,
            snap1.zcode.usage.iter().map(|u| u.reqs()).sum::<u64>(),
            ag_tot + cl_tot + cx_tot + dsh_tot + km_tot + mm_tot + zc_tot
        );
        assert!(snap1.summary.days >= 1);
    }
}
