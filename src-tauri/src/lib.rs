pub mod collectors;
pub mod models;
pub mod pricing;
pub mod watcher;

use collectors::{RefreshScope, UsageEngine, PLATFORMS};
use models::DashboardSnapshot;
use pricing::{AppPreferences, PreferencesPatch, PricingTable, TrayMode};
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
    let snap = match guard.set_preferences(clean.clone()) {
        Some(snap) => Some(snap),
        None if refresh_if_missing => Some(guard.refresh(RefreshScope::All)),
        None => None,
    };
    Ok((clean, snap))
}

#[tauri::command]
async fn save_preferences(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: PreferencesPatch,
) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        update_preferences(&engine, |p| p.with_patch(patch), true)?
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

/// 已启用平台的今日 `(菜单项 ID, 显示名, Token, 费用)`，按平台清单顺序排列
fn enabled_today_rows(snap: &DashboardSnapshot) -> Vec<(String, &'static str, u64, f64)> {
    PLATFORMS
        .iter()
        .filter(|p| snap.preferences.is_platform_enabled(p.id))
        .map(|p| {
            (
                format!("stat_{}", p.id),
                p.name,
                *snap.live.today_tokens_by_platform.get(p.id),
                *snap.live.today_by_platform.get(p.id),
            )
        })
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
                    let (snap, stale) = {
                        let mut guard = lock_engine(&engine_watch);
                        let snap = guard.refresh(scope);
                        (snap, guard.stale_platforms())
                    };
                    publish_snapshot(&handle_watch, &snap);
                    stale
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
    use super::format_usd;

    #[test]
    fn verify_format_usd_rounding() {
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(999.996), "$1,000.00");
        assert_eq!(format_usd(1000.996), "$1,001.00");
        assert_eq!(format_usd(1234567.894), "$1,234,567.89");
        assert_eq!(format_usd(-5.0), "$0.00");
    }
}
