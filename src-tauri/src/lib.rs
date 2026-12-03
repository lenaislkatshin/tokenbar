pub mod collectors;
pub mod models;
pub mod pricing;
pub mod watcher;

use collectors::UsageEngine;
use models::DashboardSnapshot;
use pricing::{AppPreferences, PricingTable};
use std::sync::{Arc, Mutex};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};

const TRAY_ID: &str = "tokenbar-tray";
const EVENT_USAGE_UPDATED: &str = "usage-updated";

struct AppState {
    engine: Arc<Mutex<UsageEngine>>,
}

#[tauri::command]
async fn get_snapshot(state: State<'_, AppState>) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = engine.lock().map_err(|e| e.to_string())?;
        if let Some(snap) = guard.last_snapshot.clone() {
            return Ok(snap);
        }
        Ok(guard.refresh(vec!["init".into()]))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn refresh_now(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        let mut guard = engine.lock().map_err(|e| e.to_string())?;
        Ok::<_, String>(guard.refresh(vec!["manual".into()]))
    })
    .await
    .map_err(|e| e.to_string())??;
    update_tray(&app, &snap);
    let _ = app.emit(EVENT_USAGE_UPDATED, &snap);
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
        let mut guard = engine.lock().map_err(|e| e.to_string())?;
        guard.pricing = clean;
        Ok::<_, String>(guard.refresh(vec!["pricing".into()]))
    })
    .await
    .map_err(|e| e.to_string())??;
    update_tray(&app, &snap);
    let _ = app.emit(EVENT_USAGE_UPDATED, &snap);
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
        let mut guard = engine.lock().map_err(|e| e.to_string())?;
        guard.pricing = default_table;
        Ok::<_, String>(guard.refresh(vec!["pricing".into()]))
    })
    .await
    .map_err(|e| e.to_string())??;
    update_tray(&app, &snap);
    let _ = app.emit(EVENT_USAGE_UPDATED, &snap);
    Ok(snap)
}

#[tauri::command]
async fn save_preferences(
    app: AppHandle,
    state: State<'_, AppState>,
    preferences: AppPreferences,
) -> Result<DashboardSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let snap = tauri::async_runtime::spawn_blocking(move || {
        let mut clean = preferences;
        clean.cycle_start_weekday = clean.cycle_start_weekday.min(6);
        PricingTable::save_prefs(&clean)?;
        let mut guard = engine.lock().map_err(|e| e.to_string())?;
        let cycle_changed = guard.preferences.cycle_start_weekday != clean.cycle_start_weekday;
        guard.preferences = clean;
        if cycle_changed || guard.last_snapshot.is_none() {
            Ok::<_, String>(guard.refresh(vec!["prefs".into()]))
        } else {
            let prefs = guard.preferences.clone();
            let mut existing = guard.last_snapshot.clone().expect("checked is_some");
            existing.preferences = prefs;
            guard.last_snapshot = Some(existing.clone());
            Ok::<_, String>(existing)
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    update_tray(&app, &snap);
    let _ = app.emit(EVENT_USAGE_UPDATED, &snap);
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

fn build_tray_menu(
    app: &AppHandle,
    snap: Option<&DashboardSnapshot>,
) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "open", "打开主面板", true, Some("CmdOrCtrl+O"))?;
    let sep1 = PredefinedMenuItem::separator(app)?;

    let menu = Menu::new(app)?;
    menu.append(&open_item)?;
    menu.append(&sep1)?;

    let tray_mode = snap
        .map(|s| s.preferences.tray_mode.as_str())
        .unwrap_or("today");

    if let Some(s) = snap {
        let today_line = MenuItem::with_id(
            app,
            "stat_today",
            format!(
                "今日合计：{} Token · {}（{} 次请求）",
                format_tok(s.live.today_tokens),
                format_usd(s.live.today_cost),
                s.live.today_requests
            ),
            false,
            None::<&str>,
        )?;
        let ag_line = MenuItem::with_id(
            app,
            "stat_ag",
            format!(
                "  Antigravity：{} · {}",
                format_tok(s.live.today_tokens_by_platform.antigravity),
                format_usd(s.live.today_by_platform.antigravity)
            ),
            false,
            None::<&str>,
        )?;
        let cx_line = MenuItem::with_id(
            app,
            "stat_cx",
            format!(
                "  Codex：{} · {}",
                format_tok(s.live.today_tokens_by_platform.codex),
                format_usd(s.live.today_by_platform.codex)
            ),
            false,
            None::<&str>,
        )?;
        let cl_line = MenuItem::with_id(
            app,
            "stat_cl",
            format!(
                "  Claude Code：{} · {}",
                format_tok(s.live.today_tokens_by_platform.claude),
                format_usd(s.live.today_by_platform.claude)
            ),
            false,
            None::<&str>,
        )?;
        let zc_line = MenuItem::with_id(
            app,
            "stat_zc",
            format!(
                "  Zcode：{} · {}",
                format_tok(s.live.today_tokens_by_platform.zcode),
                format_usd(s.live.today_by_platform.zcode)
            ),
            false,
            None::<&str>,
        )?;
        let dsh_line = MenuItem::with_id(
            app,
            "stat_dsh",
            format!(
                "  DeepSeek Harness：{} · {}",
                format_tok(s.live.today_tokens_by_platform.dsh),
                format_usd(s.live.today_by_platform.dsh)
            ),
            false,
            None::<&str>,
        )?;
        let week_line = MenuItem::with_id(
            app,
            "stat_week",
            format!(
                "本周期累计：{} Token · {}",
                format_tok(s.live.cur_week_tokens),
                format_usd(s.live.cur_week_cost)
            ),
            false,
            None::<&str>,
        )?;
        menu.append(&today_line)?;
        menu.append(&ag_line)?;
        menu.append(&cx_line)?;
        menu.append(&cl_line)?;
        menu.append(&zc_line)?;
        menu.append(&dsh_line)?;
        menu.append(&week_line)?;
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
    let mode_today = CheckMenuItem::with_id(
        app,
        "tray_mode_today",
        "顶栏显示今日 Token",
        true,
        tray_mode == "today",
        None::<&str>,
    )?;
    let mode_week = CheckMenuItem::with_id(
        app,
        "tray_mode_cur_week",
        "顶栏显示本周期 Token",
        true,
        tray_mode == "cur_week",
        None::<&str>,
    )?;
    let mode_icon = CheckMenuItem::with_id(
        app,
        "tray_mode_icon_only",
        "顶栏仅显示图标",
        true,
        tray_mode == "icon_only",
        None::<&str>,
    )?;

    let sep3 = PredefinedMenuItem::separator(app)?;
    let refresh_item = MenuItem::with_id(app, "refresh", "立即刷新", true, Some("CmdOrCtrl+R"))?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 TokenBar", true, Some("CmdOrCtrl+Q"))?;

    menu.append(&sep2)?;
    menu.append(&mode_today)?;
    menu.append(&mode_week)?;
    menu.append(&mode_icon)?;
    menu.append(&sep3)?;
    menu.append(&refresh_item)?;
    menu.append(&quit_item)?;
    Ok(menu)
}

fn update_tray(app: &AppHandle, snap: &DashboardSnapshot) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let title = match snap.preferences.tray_mode.as_str() {
        "icon_only" => String::new(),
        "cur_week" => format!(" {}", format_tok(snap.live.cur_week_tokens)),
        _ => format!(" {}", format_tok(snap.live.today_tokens)),
    };
    let _ = tray.set_title(Some(title));
    let tooltip = format!(
        "TokenBar · 今日 {} ({}) / 本周期 {} ({})",
        format_tok(snap.live.today_tokens),
        format_usd(snap.live.today_cost),
        format_tok(snap.live.cur_week_tokens),
        format_usd(snap.live.cur_week_cost)
    );
    let _ = tray.set_tooltip(Some(tooltip));
    if let Ok(menu) = build_tray_menu(app, Some(snap)) {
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

            // 构建 macOS 原生菜单栏常驻图标（使用 template 图标自动适配深浅顶栏）
            let tray_icon = Image::from_bytes(include_bytes!("../icons/tray-template.png"))?;
            let init_menu = build_tray_menu(&handle, None)?;
            let engine_for_menu = Arc::clone(&engine);

            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon_templated(tray_icon)
                .title(" ...")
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
                                let snap = {
                                    let mut guard = eng.lock().unwrap();
                                    guard.refresh(vec!["manual".into()])
                                };
                                update_tray(&h, &snap);
                                let _ = h.emit(EVENT_USAGE_UPDATED, &snap);
                            });
                        }
                        "tray_mode_today" | "tray_mode_cur_week" | "tray_mode_icon_only" => {
                            let mode = id.trim_start_matches("tray_mode_").to_string();
                            let snap_opt = {
                                let mut guard = engine_for_menu.lock().unwrap();
                                guard.preferences.tray_mode = mode;
                                let prefs = guard.preferences.clone();
                                let _ = PricingTable::save_prefs(&prefs);
                                if let Some(ref mut s) = guard.last_snapshot {
                                    s.preferences = prefs;
                                    Some(s.clone())
                                } else {
                                    None
                                }
                            };
                            if let Some(snap) = snap_opt {
                                update_tray(app_handle, &snap);
                                let _ = app_handle.emit(EVENT_USAGE_UPDATED, &snap);
                            }
                        }
                        "quit" => {
                            app_handle.exit(0);
                        }
                        _ => {}
                    }
                })
                .build(app)?;

            // 后台线程执行首次冷扫描并启动 FSEvents 实时监听
            let engine_boot = Arc::clone(&engine);
            let handle_boot = handle.clone();
            std::thread::spawn(move || {
                let snap = {
                    let mut guard = engine_boot.lock().unwrap();
                    guard.refresh(vec!["init".into()])
                };
                update_tray(&handle_boot, &snap);
                let _ = handle_boot.emit(EVENT_USAGE_UPDATED, &snap);

                let engine_watch = Arc::clone(&engine_boot);
                let handle_watch = handle_boot.clone();
                watcher::start_watcher(move |platforms| {
                    let snap = {
                        let mut guard = engine_watch.lock().unwrap();
                        guard.refresh(platforms)
                    };
                    update_tray(&handle_watch, &snap);
                    let _ = handle_watch.emit(EVENT_USAGE_UPDATED, &snap);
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
    use super::collectors::{latest_cycle_start, UsageEngine};
    use super::format_usd;
    use super::pricing::{is_deepseek_off_peak, PricingTable};
    use chrono::{NaiveDate, TimeZone, Utc};

    #[test]
    fn verify_format_usd_rounding() {
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(999.996), "$1,000.00");
        assert_eq!(format_usd(1000.996), "$1,001.00");
        assert_eq!(format_usd(1234567.894), "$1,234,567.89");
        assert_eq!(format_usd(-5.0), "$0.00");
    }

    #[test]
    fn verify_pricing_and_deepseek_off_peak() {
        let tbl = PricingTable::default_table();
        let carbon = tbl
            .antigravity_cost("Gemini 4 Carbon", 1_000_000, 1_000_000, 1_000_000)
            .unwrap();
        assert!((carbon.c_in - 4.0).abs() < 1e-9);
        assert!((carbon.c_cr - 0.20).abs() < 1e-9);
        assert!((carbon.c_out - 20.0).abs() < 1e-9);
        assert!((carbon.cache_saved - 3.80).abs() < 1e-9);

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
    }

    #[test]
    fn verify_cycle_start_weekday() {
        let thu = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        assert_eq!(
            latest_cycle_start(thu, 0),
            NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()
        );
        assert_eq!(
            latest_cycle_start(thu, 2),
            NaiveDate::from_ymd_opt(2026, 12, 2).unwrap()
        );
        assert_eq!(latest_cycle_start(thu, 3), thu);
    }

    #[test]
    fn verify_local_scan_consistency_and_speed() {
        let mut engine = UsageEngine::new();
        let snap1 = engine.refresh(vec!["test_cold".into()]);
        let ag_tot: f64 = snap1.summary.daily.iter().map(|r| r.antigravity.cost).sum();
        let cx_tot: f64 = snap1.summary.daily.iter().map(|r| r.codex.cost).sum();
        let cl_tot: f64 = snap1.summary.daily.iter().map(|r| r.claude.cost).sum();
        let zc_tot: f64 = snap1.summary.daily.iter().map(|r| r.zcode.cost).sum();
        let dsh_tot: f64 = snap1.summary.daily.iter().map(|r| r.dsh.cost).sum();

        // 校验总览按日 Token 汇总与模型账单 all 以及五端专项页严格一致
        let daily_tok = |pick: fn(
            &super::models::SummaryDailyRow,
        ) -> &super::models::PlatformDayBucket|
         -> u64 {
            snap1
                .summary
                .daily
                .iter()
                .map(|r| {
                    let b = pick(r);
                    b.r#in + b.cr + b.cw + b.out
                })
                .sum()
        };
        let ag_tok_d = daily_tok(|r| &r.antigravity);
        let cx_tok_d = daily_tok(|r| &r.codex);
        let cl_tok_d = daily_tok(|r| &r.claude);
        let zc_tok_d = daily_tok(|r| &r.zcode);
        let dsh_tok_d = daily_tok(|r| &r.dsh);

        let ag_tok_u: u64 = snap1
            .antigravity
            .usage
            .iter()
            .map(|u| u.6 + u.7 + u.8)
            .sum();
        let cx_tok_u: u64 = snap1
            .codex
            .usage
            .iter()
            .map(|u| u.6 + u.7 + u.8 + u.9)
            .sum();
        let cl_tok_u: u64 = snap1
            .claude
            .usage
            .iter()
            .map(|u| u.5 + u.6 + u.7 + u.8 + u.9)
            .sum();
        let zc_tok_u: u64 = snap1
            .zcode
            .usage
            .iter()
            .map(|u| u.6 + u.7 + u.8 + u.9)
            .sum();
        let dsh_tok_u: u64 = snap1.dsh.usage.iter().map(|u| u.6 + u.7 + u.8 + u.9).sum();

        assert_eq!(ag_tok_d, ag_tok_u, "AG daily vs detail tokens mismatch");
        assert_eq!(cx_tok_d, cx_tok_u, "CX daily vs detail tokens mismatch");
        assert_eq!(cl_tok_d, cl_tok_u, "CL daily vs detail tokens mismatch");
        assert_eq!(zc_tok_d, zc_tok_u, "ZC daily vs detail tokens mismatch");
        assert_eq!(dsh_tok_d, dsh_tok_u, "DSH daily vs detail tokens mismatch");

        let model_all_tok: u64 = snap1.summary.models["all"]
            .iter()
            .map(|m| m.r#in + m.cr + m.cw + m.out)
            .sum();
        assert_eq!(
            model_all_tok,
            ag_tok_d + cx_tok_d + cl_tok_d + zc_tok_d + dsh_tok_d,
            "summary models[all] vs daily tokens mismatch"
        );

        println!(
            "[COLD {}ms] range={}..{} | AG=${:.2} | CX=${:.2} | CL=${:.2} | ZC=${:.2} ({} reqs) | DSH=${:.2} ({} reqs) | TOTAL=${:.2}",
            snap1.scan_duration_ms,
            snap1.summary.range_start,
            snap1.summary.range_end,
            ag_tot,
            cx_tot,
            cl_tot,
            zc_tot,
            snap1.zcode.usage.iter().map(|u| u.5).sum::<u64>(),
            dsh_tot,
            snap1.dsh.usage.iter().map(|u| u.5).sum::<u64>(),
            ag_tot + cx_tot + cl_tot + zc_tot + dsh_tot
        );
        println!(
            "TOKENS: AG={} CX={} CL={} ZC={} DSH={}",
            ag_tok_d, cx_tok_d, cl_tok_d, zc_tok_d, dsh_tok_d
        );
        println!(
            "UNPRICED: ag={:?} cx={:?} cl={:?} zc={:?} dsh={:?}",
            snap1.summary.meta.ag_unpriced,
            snap1.summary.meta.cx_unpriced,
            snap1.summary.meta.cl_unpriced,
            snap1.summary.meta.zc_unpriced,
            snap1.summary.meta.dsh_unpriced
        );
        let snap2 = engine.refresh(vec!["test_warm".into()]);
        println!(
            "[WARM {}ms] incremental re-aggregate",
            snap2.scan_duration_ms
        );
        assert!(snap1.summary.days >= 1);
    }
}
