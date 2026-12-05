import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  disable as disableAutostart,
  enable as enableAutostart,
  isEnabled as isAutostartEnabled,
} from "@tauri-apps/plugin-autostart";
import { Moon, RefreshCw, Settings, Sun } from "lucide-react";
import {
  AppPreferences,
  DashboardSnapshot,
  PlatformFilter,
  PlatformId,
  PricingTable,
  RangeKey,
} from "./types";
import { ALL_PLATFORMS, fmtInt, fmtTok, fmtUSD, PLATFORM_META } from "./utils/format";
import { AnimatedNumber } from "./components/AnimatedNumber";
import { PlatformLogo } from "./components/PlatformLogo";
import { OverviewView } from "./views/OverviewView";
import { LiveView } from "./views/LiveView";
import { ModelsView, ModelsViewMode } from "./views/ModelsView";
import { AntigravityView } from "./views/AntigravityView";
import { CodexView } from "./views/CodexView";
import { ClaudeView } from "./views/ClaudeView";
import { ZcodeView } from "./views/ZcodeView";
import { DshView } from "./views/DshView";
import { SettingsModal, ThemeChoice } from "./views/SettingsModal";

type NavView =
  "overview" | "live" | "models" | "antigravity" | "codex" | "claude" | "zcode" | "dsh";

const VIEW_SHORTCUTS: Record<string, NavView> = {
  "1": "overview",
  "2": "live",
  "3": "models",
  "4": "antigravity",
  "5": "codex",
  "6": "claude",
  "7": "zcode",
  "8": "dsh",
};

const VIEW_TITLES: Record<NavView, string> = {
  overview: "总览",
  live: "实时动态",
  models: "模型账单",
  antigravity: "Antigravity",
  codex: "Codex",
  claude: "Claude Code",
  zcode: "Zcode",
  dsh: "DeepSeek Harness",
};

export function App() {
  const [data, setData] = useState<DashboardSnapshot | null>(null);
  const [error, setError] = useState<string>("");
  const [view, setView] = useState<NavView>("overview");
  const [range, setRange] = useState<RangeKey>("all");
  const [platform, setPlatform] = useState<PlatformFilter>("all");
  const [modelsViewMode, setModelsViewMode] = useState<ModelsViewMode>("rank");
  const [refreshing, setRefreshing] = useState(false);
  const [freshUpdate, setFreshUpdate] = useState(false);
  const [recentDelta, setRecentDelta] = useState<number>(0);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [autostart, setAutostart] = useState(false);
  const [theme, setTheme] = useState<ThemeChoice>(() => {
    const saved = localStorage.getItem("tokenbar-theme");
    return saved === "light" || saved === "dark" || saved === "system" ? saved : "system";
  });
  const [systemDark, setSystemDark] = useState(
    () => window.matchMedia("(prefers-color-scheme: dark)").matches
  );

  const flashTimer = useRef<number | null>(null);
  const deltaTimer = useRef<number | null>(null);
  const themeTimerRef = useRef<number | null>(null);
  const themeInitializedRef = useRef(false);
  const lastTodayTokRef = useRef<number | null>(null);
  const mainCanvasRef = useRef<HTMLElement | null>(null);
  const navBtnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const navMeasuredRef = useRef(false);
  const [navPill, setNavPill] = useState<{
    top: number;
    height: number;
    ready: boolean;
    animate: boolean;
  }>({
    top: 0,
    height: 0,
    ready: false,
    animate: false,
  });

  const isDark = theme === "dark" || (theme === "system" && systemDark);

  useEffect(() => {
    mainCanvasRef.current?.scrollTo({ top: 0 });
  }, [view]);

  useLayoutEffect(() => {
    const btn = navBtnRefs.current[view];
    if (!btn) return;
    const animate = navMeasuredRef.current;
    navMeasuredRef.current = true;
    setNavPill({ top: btn.offsetTop, height: btn.offsetHeight, ready: true, animate });
  }, [view]);

  useEffect(() => {
    return () => {
      if (flashTimer.current) window.clearTimeout(flashTimer.current);
      if (deltaTimer.current) window.clearTimeout(deltaTimer.current);
      if (themeTimerRef.current) window.clearTimeout(themeTimerRef.current);
    };
  }, []);

  const noteUpdate = useCallback((newTodayTok?: number) => {
    setFreshUpdate(true);
    if (flashTimer.current) window.clearTimeout(flashTimer.current);
    flashTimer.current = window.setTimeout(() => setFreshUpdate(false), 1800);

    if (typeof newTodayTok === "number") {
      if (lastTodayTokRef.current !== null) {
        const diff = newTodayTok - lastTodayTokRef.current;
        if (diff > 0) {
          setRecentDelta(diff);
          if (deltaTimer.current) window.clearTimeout(deltaTimer.current);
          deltaTimer.current = window.setTimeout(() => setRecentDelta(0), 8000);
        }
      }
      lastTodayTokRef.current = newTodayTok;
    }
  }, []);

  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onSystemChange = (e: MediaQueryListEvent) => setSystemDark(e.matches);
    mq.addEventListener("change", onSystemChange);
    return () => mq.removeEventListener("change", onSystemChange);
  }, []);

  useEffect(() => {
    const root = document.documentElement;
    if (themeInitializedRef.current) {
      root.classList.add("theme-transition");
      if (themeTimerRef.current) window.clearTimeout(themeTimerRef.current);
      themeTimerRef.current = window.setTimeout(
        () => root.classList.remove("theme-transition"),
        260
      );
    }
    themeInitializedRef.current = true;
    root.setAttribute("data-theme", isDark ? "dark" : "light");
    localStorage.setItem("tokenbar-theme", theme);
  }, [theme, isDark]);

  useEffect(() => {
    let active = true;
    invoke<DashboardSnapshot>("get_snapshot")
      .then((snap) => {
        if (active) {
          lastTodayTokRef.current = snap.live.today_tokens;
          setData(snap);
        }
      })
      .catch((err) => {
        if (active) setError(String(err));
      });

    isAutostartEnabled()
      .then((v) => {
        if (active) setAutostart(v);
      })
      .catch(() => {});

    const unlistenPromise = listen<DashboardSnapshot>("usage-updated", (event) => {
      if (!active) return;
      setData(event.payload);
      noteUpdate(event.payload.live.today_tokens);
    });

    return () => {
      active = false;
      unlistenPromise.then((fn) => fn());
    };
  }, [noteUpdate]);

  const handleManualRefresh = useCallback(async () => {
    if (refreshing) return;
    setRefreshing(true);
    try {
      const snap = await invoke<DashboardSnapshot>("refresh_now");
      setData(snap);
      noteUpdate(snap.live.today_tokens);
    } catch (e) {
      setError(String(e));
    } finally {
      setRefreshing(false);
    }
  }, [refreshing, noteUpdate]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!e.metaKey && !e.ctrlKey) return;
      if (VIEW_SHORTCUTS[e.key]) {
        e.preventDefault();
        setView(VIEW_SHORTCUTS[e.key]);
      } else if (e.key === "r" || e.key === "R") {
        e.preventDefault();
        handleManualRefresh();
      } else if (e.key === ",") {
        e.preventDefault();
        setSettingsOpen((v) => !v);
      } else if (e.key === "d" || e.key === "D") {
        e.preventDefault();
        setTheme(isDark ? "light" : "dark");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [handleManualRefresh, isDark]);

  const openModelsFor = useCallback((pid: PlatformId, targetRange?: RangeKey) => {
    setPlatform(pid);
    if (targetRange) setRange(targetRange);
    setModelsViewMode("rank");
    setView("models");
  }, []);

  const handleToggleAutostart = async () => {
    if (autostart) {
      await disableAutostart();
      setAutostart(false);
    } else {
      await enableAutostart();
      setAutostart(true);
    }
  };

  const handleSavePreferences = async (prefs: AppPreferences) => {
    const snap = await invoke<DashboardSnapshot>("save_preferences", { preferences: prefs });
    setData(snap);
  };

  const handleSavePricing = async (pricing: PricingTable) => {
    const snap = await invoke<DashboardSnapshot>("save_pricing", { pricing });
    setData(snap);
    noteUpdate(snap.live.today_tokens);
    return snap.pricing;
  };

  const handleResetPricing = async () => {
    const snap = await invoke<DashboardSnapshot>("reset_pricing");
    setData(snap);
    noteUpdate(snap.live.today_tokens);
    return snap.pricing;
  };

  const unpricedCount = data
    ? ALL_PLATFORMS.reduce(
        (sum, pid) => sum + Object.keys(data.summary.unpriced[pid] || {}).length,
        0
      )
    : 0;

  const live = data?.live;
  const todayTokTot = Math.max(1, live?.today_tokens || 0);
  const topbarRange = (() => {
    if (!data) return "";
    if (view === "live") {
      return `今日 ${data.live.today_date}`;
    }
    if (
      view === "antigravity" ||
      view === "codex" ||
      view === "claude" ||
      view === "zcode" ||
      view === "dsh"
    ) {
      const detail = data[view];
      return detail.first_day ? `${detail.first_day} – ${detail.today}` : "";
    }
    const S = data.summary;
    if (range === "today") return S.today_date;
    const rawStart =
      range === "week"
        ? S.week_start
        : range === "d30"
          ? S.d30_start
          : range === "d90"
            ? S.d90_start
            : S.range_start;
    const start = rawStart > S.range_start ? rawStart : S.range_start;
    return `${start} – ${S.range_end}`;
  })();

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="sidebar-drag" data-tauri-drag-region />

        <nav className="sidebar-nav-wrap" aria-label="视图切换">
          <div className="nav-section">账本</div>
          {(
            [
              ["overview", "总览"],
              ["live", "实时动态"],
              ["models", "模型账单"],
            ] as [NavView, string][]
          ).map(([id, label]) => (
            <button
              key={id}
              ref={(el) => {
                navBtnRefs.current[id] = el;
              }}
              type="button"
              className={`nav-item ${view === id ? "active" : ""}`}
              onClick={() => setView(id)}
            >
              <span>{label}</span>
              {id === "live" && live && live.today_requests > 0 && (
                <span className="nav-item-val num">{fmtInt(live.today_requests)}</span>
              )}
            </button>
          ))}

          <div className="nav-section">平台</div>
          {ALL_PLATFORMS.map((pid) => {
            const pm = PLATFORM_META[pid];
            const todayTok = live?.today_tokens_by_platform[pid] || 0;
            return (
              <button
                key={pid}
                ref={(el) => {
                  navBtnRefs.current[pid] = el;
                }}
                type="button"
                className={`nav-item ${view === pid ? "active" : ""}`}
                onClick={() => setView(pid)}
              >
                <span className="nav-item-left">
                  <PlatformLogo platform={pid} size={14} />
                  <span className="truncate">{pm.navName}</span>
                </span>
                <span className="nav-item-val num">{todayTok > 0 ? fmtTok(todayTok) : ""}</span>
              </button>
            );
          })}
          {navPill.ready && (
            <span
              className="nav-active-pill"
              style={{
                transform: `translate3d(0, ${navPill.top}px, 0)`,
                height: navPill.height,
                transition: navPill.animate ? undefined : "none",
              }}
              aria-hidden="true"
            />
          )}
        </nav>

        {live && (
          <button
            type="button"
            className="sidebar-foot"
            onClick={() => setView("live")}
            title={`今日 ${fmtUSD(live.today_cost)} · ${fmtInt(live.today_requests)} 次请求`}
          >
            <div className="sf-label">
              <span>今日 Token</span>
            </div>
            <div className="sf-amount">
              <AnimatedNumber value={live.today_tokens} formatter={(v) => fmtTok(v)} />
            </div>
            <div className="sf-meter">
              {ALL_PLATFORMS.filter((p) => live.today_tokens_by_platform[p] > 0).map((p) => (
                <span
                  key={p}
                  style={{
                    width: `${(live.today_tokens_by_platform[p] / todayTokTot) * 100}%`,
                    background: PLATFORM_META[p].cssVar,
                  }}
                />
              ))}
            </div>
            <div className="sf-meta num">{fmtUSD(live.today_cost)}</div>
          </button>
        )}
      </aside>

      <div className="workspace">
        <header className="topbar" data-tauri-drag-region>
          <div className="topbar-inner" data-tauri-drag-region>
            <div className="topbar-title" data-tauri-drag-region>
              <span>{VIEW_TITLES[view]}</span>
              {topbarRange && <span className="topbar-sub num">{topbarRange}</span>}
            </div>

            <div className="topbar-actions">
              {data && unpricedCount > 0 && (
                <button
                  type="button"
                  className="topbar-alert num"
                  onClick={() => setSettingsOpen(true)}
                  title="存在未录入单价的模型，点击补录以计入 API 等价费用"
                >
                  <span className="warn-dot" />
                  {unpricedCount} 个未定价
                </button>
              )}
              {data && (
                <span
                  className={`sync-status ${recentDelta > 0 ? "num" : "mono"} ${freshUpdate || recentDelta > 0 ? "fresh" : ""}`}
                  title={
                    recentDelta > 0
                      ? `刚刚新增 ${fmtTok(recentDelta)} · 最近扫描 ${data.generated_at.slice(11)}`
                      : `最近扫描 ${data.generated_at.slice(11)} · 今日 ${fmtTok(data.live.today_tokens)} (${fmtUSD(data.live.today_cost)})`
                  }
                >
                  <span className="status-dot" />
                  {recentDelta > 0 ? `+${fmtTok(recentDelta)}` : data.generated_at.slice(11)}
                </span>
              )}
              <button
                type="button"
                className="icon-btn"
                onClick={handleManualRefresh}
                title="刷新 (⌘R)"
                aria-label="刷新"
              >
                <RefreshCw size={14} className={refreshing ? "spin" : ""} />
              </button>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setTheme(isDark ? "light" : "dark")}
                title="切换浅色 / 深色 (⌘D)"
                aria-label="切换主题"
              >
                {isDark ? <Sun size={14} /> : <Moon size={14} />}
              </button>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setSettingsOpen(true)}
                title="设置与单价 (⌘,)"
                aria-label="设置"
              >
                <Settings size={14} />
              </button>
            </div>
          </div>
        </header>

        <main className="main-canvas" ref={mainCanvasRef}>
          {error && !data ? (
            <div style={{ maxWidth: 420, margin: "120px auto", textAlign: "center" }}>
              <div style={{ fontWeight: 600, marginBottom: 8 }}>无法读取本地会话记录</div>
              <div className="text-muted" style={{ fontSize: 13, marginBottom: 16 }}>
                {error}
              </div>
              <button type="button" className="btn btn-primary" onClick={handleManualRefresh}>
                重新扫描
              </button>
            </div>
          ) : !data ? (
            <div
              className="text-muted"
              style={{
                height: "100%",
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                justifyContent: "center",
                gap: 10,
              }}
            >
              <RefreshCw size={18} className="spin" />
              <div className="text-ink2" style={{ fontSize: 13.5 }}>
                正在读取本地记录…
              </div>
            </div>
          ) : (
            <div key={view} className="view-enter">
              {view === "overview" && (
                <OverviewView
                  data={data}
                  range={range}
                  onRangeChange={setRange}
                  platform={platform}
                  onPlatformChange={setPlatform}
                  onNavigate={(v) => setView(v as NavView)}
                />
              )}
              {view === "live" && (
                <LiveView data={data} onNavigate={(v) => setView(v as NavView)} />
              )}
              {view === "models" && (
                <ModelsView
                  data={data}
                  range={range}
                  onRangeChange={setRange}
                  platform={platform}
                  onPlatformChange={setPlatform}
                  viewMode={modelsViewMode}
                  onViewModeChange={setModelsViewMode}
                />
              )}
              {view === "antigravity" && (
                <AntigravityView
                  data={data}
                  onOpenModels={(r) => openModelsFor("antigravity", r)}
                />
              )}
              {view === "codex" && (
                <CodexView data={data} onOpenModels={(r) => openModelsFor("codex", r)} />
              )}
              {view === "claude" && (
                <ClaudeView data={data} onOpenModels={(r) => openModelsFor("claude", r)} />
              )}
              {view === "zcode" && (
                <ZcodeView data={data} onOpenModels={(r) => openModelsFor("zcode", r)} />
              )}
              {view === "dsh" && (
                <DshView data={data} onOpenModels={(r) => openModelsFor("dsh", r)} />
              )}
            </div>
          )}
        </main>
      </div>

      {data && (
        <SettingsModal
          open={settingsOpen}
          onClose={() => setSettingsOpen(false)}
          data={data}
          theme={theme}
          onThemeChange={setTheme}
          autostartEnabled={autostart}
          onToggleAutostart={handleToggleAutostart}
          onSavePreferences={handleSavePreferences}
          onSavePricing={handleSavePricing}
          onResetPricing={handleResetPricing}
        />
      )}
    </div>
  );
}

export default App;
