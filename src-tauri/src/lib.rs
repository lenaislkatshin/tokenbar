pub mod collectors;
pub mod models;
pub mod pricing;
pub mod watcher;

use collectors::{RefreshScope, UsageEngine, PLATFORMS};
use models::{DashboardSnapshot, TraySnapshot};
use pricing::{AppPreferences, PreferencesPatch, PricingTable, TrayMode};
use serde::Serialize;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Rect, RunEvent, State, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

const TRAY_ID: &str = "tokenbar-tray";
const MAIN_WINDOW_LABEL: &str = "main";
const TRAY_WINDOW_LABEL: &str = "tray";
const TRAY_WIDTH: f64 = 308.0;
const TRAY_DEFAULT_HEIGHT: f64 = 320.0;
const TRAY_BLUR_GUARD: Duration = Duration::from_millis(250);
const EVENT_USAGE_UPDATED: &str = "usage-updated";
const EVENT_NAVIGATE_VIEW: &str = "navigate-view";

struct AppState {
    engine: Arc<Mutex<UsageEngine>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum WindowSnapshot {
    Dashboard(DashboardSnapshot),
    Tray(TraySnapshot),
}

impl WindowSnapshot {
    fn for_window(snap: DashboardSnapshot, window: &WebviewWindow) -> Self {
        if window.label() == TRAY_WINDOW_LABEL {
            Self::Tray(TraySnapshot::from(&snap))
        } else {
            Self::Dashboard(snap)
        }
    }
}

fn lock_engine(engine: &Mutex<UsageEngine>) -> MutexGuard<'_, UsageEngine> {
    engine.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit_snapshot(app: &AppHandle, label: &str, snap: &DashboardSnapshot) {
    if label == TRAY_WINDOW_LABEL {
        let _ = app.emit_to(label, EVENT_USAGE_UPDATED, TraySnapshot::from(snap));
    } else {
        let _ = app.emit_to(label, EVENT_USAGE_UPDATED, snap);
    }
}

/// 更新托盘，并向可见窗口推送其使用的快照。重新获得焦点时由 `push_latest_snapshot` 补发。
fn publish_snapshot(app: &AppHandle, snap: &DashboardSnapshot) {
    update_tray(app, snap);
    for (label, win) in app.webview_windows() {
        if win.is_visible().unwrap_or(false) {
            emit_snapshot(app, &label, snap);
        }
    }
}

/// 窗口获得焦点时补发最新快照，前端按 `revision` 忽略已收到的版本。
/// 在后台线程取锁，避免巡检刷新持锁期间阻塞主线程
fn push_latest_snapshot(app: &AppHandle, label: &'static str) {
    let app = app.clone();
    std::thread::spawn(move || {
        let engine = Arc::clone(&app.state::<AppState>().engine);
        let snap = lock_engine(&engine).last_snapshot.clone();
        if let Some(snap) = snap {
            emit_snapshot(&app, label, &snap);
        }
    });
}

#[tauri::command]
async fn get_snapshot(
    app: AppHandle,
    state: State<'_, AppState>,
    window: WebviewWindow,
) -> Result<WindowSnapshot, String> {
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
    Ok(WindowSnapshot::for_window(snap, &window))
}

#[tauri::command]
async fn refresh_now(
    app: AppHandle,
    state: State<'_, AppState>,
    window: WebviewWindow,
) -> Result<WindowSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        let mut guard = lock_engine(&engine);
        guard.refresh(RefreshScope::All)
    })
    .await
    .map_err(|e| e.to_string())?;
    publish_snapshot(&app, &snap);
    Ok(WindowSnapshot::for_window(snap, &window))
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
    window: WebviewWindow,
) -> Result<WindowSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        update_preferences(&engine, |p| p.with_patch(patch), true)?
            .1
            .ok_or_else(|| "快照初始化失败".to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    publish_snapshot(&app, &snap);
    Ok(WindowSnapshot::for_window(snap, &window))
}

#[tauri::command]
fn open_main_window(app: AppHandle, view: Option<String>) {
    hide_tray_window(&app);
    show_main_window(&app);
    if let Some(target) = view {
        let _ = app.emit_to(MAIN_WINDOW_LABEL, EVENT_NAVIGATE_VIEW, target);
    }
}

#[tauri::command]
fn hide_tray_popover(app: AppHandle) {
    hide_tray_window(&app);
}

#[tauri::command]
fn resize_tray_popover(app: AppHandle, height: f64) {
    if !height.is_finite() {
        return;
    }
    let clamped = height.clamp(160.0, 560.0);
    if let Some(win) = app.get_webview_window(TRAY_WINDOW_LABEL) {
        let _ = win.set_size(LogicalSize::new(TRAY_WIDTH, clamped));
    }
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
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
    if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn hide_tray_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(TRAY_WINDOW_LABEL) {
        let _ = win.hide();
    }
}

/// 将菜单栏面板水平居中对齐到托盘图标下方，同时贴合所在屏幕工作区边界避免裁切
fn position_tray_popover(win: &WebviewWindow, rect: Rect) {
    let monitors = win.available_monitors().unwrap_or_default();
    let fallback_monitor = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten());

    let anchor_scale = fallback_monitor
        .as_ref()
        .map(|m| m.scale_factor())
        .unwrap_or(1.0);
    let raw_pos = rect.position.to_physical::<f64>(anchor_scale);
    let raw_size = rect.size.to_physical::<f64>(anchor_scale);
    let raw_cx = raw_pos.x + raw_size.width / 2.0;
    let raw_cy = raw_pos.y + raw_size.height / 2.0;

    let monitor = monitors
        .into_iter()
        .find(|m| {
            let p = m.position();
            let s = m.size();
            let x0 = p.x as f64;
            let y0 = p.y as f64;
            raw_cx >= x0
                && raw_cx <= x0 + s.width as f64
                && raw_cy >= y0
                && raw_cy <= y0 + s.height as f64
        })
        .or(fallback_monitor);

    let scale = monitor
        .as_ref()
        .map(|m| m.scale_factor())
        .unwrap_or(anchor_scale);
    let icon_pos = rect.position.to_physical::<f64>(scale);
    let icon_size = rect.size.to_physical::<f64>(scale);
    let win_w = win
        .outer_size()
        .map(|s| s.width as f64)
        .unwrap_or(TRAY_WIDTH * scale);

    let gap = 4.0 * scale;
    let mut x = icon_pos.x + icon_size.width / 2.0 - win_w / 2.0;
    let mut y = icon_pos.y + icon_size.height + gap;

    if let Some(m) = monitor {
        let work = m.work_area();
        let margin = 8.0 * scale;
        let min_x = work.position.x as f64 + margin;
        let max_x = (work.position.x as f64 + work.size.width as f64 - win_w - margin).max(min_x);
        x = x.clamp(min_x, max_x);
        let min_y = work.position.y as f64 + gap;
        if y < min_y {
            y = min_y;
        }
    }

    let _ = win.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
}

fn toggle_tray_popover(
    app: &AppHandle,
    rect: Rect,
    last_blur: &Mutex<Option<Instant>>,
) -> tauri::Result<()> {
    let win = app.get_webview_window(TRAY_WINDOW_LABEL);
    if let Some(win) = win.as_ref().filter(|win| win.is_visible().unwrap_or(false)) {
        return win.hide();
    }
    // 点击托盘图标收起面板时，macOS 会先触发失焦隐藏再回调 Click；短时间窗口内不重新弹出
    if let Ok(guard) = last_blur.lock() {
        if guard.is_some_and(|t| t.elapsed() < TRAY_BLUR_GUARD) {
            return Ok(());
        }
    }
    let win = match win {
        Some(win) => win,
        None => WebviewWindowBuilder::new(
            app,
            TRAY_WINDOW_LABEL,
            WebviewUrl::App("index.html?window=tray".into()),
        )
        .title("TokenBar")
        .inner_size(TRAY_WIDTH, TRAY_DEFAULT_HEIGHT)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(true)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .visible(false)
        .build()?,
    };
    position_tray_popover(&win, rect);
    win.show()?;
    win.set_focus()
}

/// 已启用平台的今日 `(Token, 费用)` 汇总
fn enabled_today_totals(snap: &DashboardSnapshot) -> (u64, f64) {
    PLATFORMS
        .iter()
        .filter(|p| snap.preferences.is_platform_enabled(p.id))
        .fold((0u64, 0.0f64), |(tok, cost), p| {
            (
                tok + *snap.live.today_tokens_by_platform.get(p.id),
                cost + *snap.live.today_by_platform.get(p.id),
            )
        })
}

/// 托盘右键极简菜单（仅保留高频操作，无装饰快捷键与静态数据行）
fn build_tray_context_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "open", "打开主面板", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let refresh_item = MenuItem::with_id(app, "refresh", "立即刷新", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 TokenBar", true, None::<&str>)?;

    let menu = Menu::new(app)?;
    menu.append(&open_item)?;
    menu.append(&sep)?;
    menu.append(&refresh_item)?;
    menu.append(&quit_item)?;
    Ok(menu)
}

fn update_tray(app: &AppHandle, snap: &DashboardSnapshot) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let (today_tok, today_cost) = enabled_today_totals(snap);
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
}

pub fn run() {
    let engine = Arc::new(Mutex::new(UsageEngine::new()));
    let last_tray_blur = Arc::new(Mutex::new(None::<Instant>));
    let state = AppState {
        engine: Arc::clone(&engine),
    };
    let blur_for_tray = Arc::clone(&last_tray_blur);
    let blur_for_win = Arc::clone(&last_tray_blur);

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
            save_preferences,
            open_main_window,
            hide_tray_popover,
            resize_tray_popover,
            quit_app
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let initial_mode = lock_engine(&engine).preferences.tray_mode;

            // 构建 macOS 原生菜单栏常驻图标：左键弹出轻量账本面板，右键弹出精简快捷菜单
            let tray_icon = Image::from_bytes(include_bytes!("../icons/tray-template.png"))?;
            let context_menu = build_tray_context_menu(&handle)?;
            let init_title = match initial_mode {
                TrayMode::IconOnly => "",
                TrayMode::Today => " ...",
            };
            let engine_for_menu = Arc::clone(&engine);

            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon_templated(tray_icon)
                .title(init_title)
                .tooltip("TokenBar · 实时监听中")
                .menu(&context_menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(move |tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        rect,
                        ..
                    } = event
                    {
                        if let Err(err) =
                            toggle_tray_popover(tray.app_handle(), rect, &blur_for_tray)
                        {
                            eprintln!("无法打开菜单栏面板：{err}");
                        }
                    }
                })
                .on_menu_event(move |app_handle, event| {
                    let id = event.id.as_ref();
                    match id {
                        "open" => {
                            hide_tray_window(app_handle);
                            show_main_window(app_handle);
                        }
                        "refresh" => {
                            let eng = Arc::clone(&engine_for_menu);
                            let h = app_handle.clone();
                            std::thread::spawn(move || {
                                let snap = lock_engine(&eng).refresh(RefreshScope::All);
                                publish_snapshot(&h, &snap);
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
                let engine_stale = Arc::clone(&engine_boot);
                let handle_watch = handle_boot.clone();
                watcher::start_watcher(
                    move |scope| {
                        let snap = lock_engine(&engine_watch).refresh(scope);
                        publish_snapshot(&handle_watch, &snap);
                    },
                    move || lock_engine(&engine_stale).stale_platforms(),
                );
            });

            Ok(())
        })
        .on_window_event(move |window, event| match window.label() {
            // 关闭主窗口时隐藏到菜单栏常驻，而不是退出进程
            MAIN_WINDOW_LABEL => match event {
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    let _ = window.hide();
                }
                WindowEvent::Focused(true) => {
                    push_latest_snapshot(window.app_handle(), MAIN_WINDOW_LABEL);
                }
                _ => {}
            },
            // 菜单栏面板首次点击时创建，收起后保留窗口以便再次打开。
            TRAY_WINDOW_LABEL => match event {
                WindowEvent::Focused(true) => {
                    push_latest_snapshot(window.app_handle(), TRAY_WINDOW_LABEL);
                }
                WindowEvent::Focused(false) => {
                    if let Ok(mut guard) = blur_for_win.lock() {
                        *guard = Some(Instant::now());
                    }
                    let _ = window.hide();
                }
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    let _ = window.hide();
                }
                _ => {}
            },
            _ => {}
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
