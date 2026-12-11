import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  disable as disableAutostart,
  enable as enableAutostart,
  isEnabled as isAutostartEnabled,
} from "@tauri-apps/plugin-autostart";
import { Moon, RefreshCw, Settings, Sun } from "lucide-react";
import {
  DashboardViewSnapshot,
  PlatformFilter,
  PlatformId,
  PreferencesPatch,
  PricingTable,
  RangeKey,
  ThemeChoice,
} from "./types";
import {
  fmtInt,
  fmtTok,
  fmtUSD,
  PLATFORM_META,
  readSavedTheme,
  resolveEnabledPlatforms,
  THEME_STORAGE_KEY,
} from "./utils/format";
import { AnimatedNumber } from "./components/AnimatedNumber";
import { PlatformLogo } from "./components/PlatformLogo";
import { TipCard, TipLine, useTip } from "./components/Tooltip";
import { OverviewView } from "./views/OverviewView";
import { LiveView } from "./views/LiveView";
import { ModelsView, ModelsViewMode } from "./views/ModelsView";
import { AntigravityView } from "./views/AntigravityView";
import { CodexView } from "./views/CodexView";
import { ClaudeView } from "./views/ClaudeView";
import { ZcodeView } from "./views/ZcodeView";
import { DshView } from "./views/DshView";
import { ThinkingAgentView } from "./views/ThinkingAgentView";
import { SettingsModal } from "./views/SettingsModal";

type NavView = "overview" | "live" | "models" | PlatformId;

const BASE_SHORTCUTS: Record<string, NavView> = {
  "1": "overview",
  "2": "live",
  "3": "models",
};

const VIEW_TITLES: Record<NavView, string> = {
  overview: "总览",
  live: "实时动态",
  models: "模型账单",
  antigravity: PLATFORM_META.antigravity.name,
  claude: PLATFORM_META.claude.name,
  codex: PLATFORM_META.codex.name,
  dsh: PLATFORM_META.dsh.name,
  grok: PLATFORM_META.grok.name,
  kimi: PLATFORM_META.kimi.name,
  minimax: PLATFORM_META.minimax.name,
  zcode: PLATFORM_META.zcode.name,
};

function readInitialView(): NavView {
  const raw = new URLSearchParams(window.location.search).get("view");
  if (raw && raw in VIEW_TITLES) {
    return raw as NavView;
  }
  return "overview";
}

export function App() {
  const [snapshot, setSnapshot] = useState<DashboardViewSnapshot | null>(null);
  const data = snapshot?.overview;
  const detail = snapshot?.detail;
  const [error, setError] = useState<string>("");
  const [view, setView] = useState<NavView>(readInitialView);
  const [range, setRange] = useState<RangeKey>("all");
  const [platform, setPlatform] = useState<PlatformFilter>("all");
  const [modelsViewMode, setModelsViewMode] = useState<ModelsViewMode>("rank");
  const [refreshing, setRefreshing] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [autostart, setAutostart] = useState(false);
  const [theme, setTheme] = useState<ThemeChoice>(readSavedTheme);
  const [systemDark, setSystemDark] = useState(
    () => window.matchMedia("(prefers-color-scheme: dark)").matches
  );

  const themeTimerRef = useRef<number | null>(null);
  const themeInitializedRef = useRef(false);
  const mainCanvasRef = useRef<HTMLElement | null>(null);
  const navBtnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const navMeasuredRef = useRef(false);
  const dashboard = useRef({
    platform: null as PlatformId | null,
    loadedPlatform: null as PlatformId | null,
    revision: -1,
    notifiedRevision: -1,
    listening: false,
    pulling: false,
    commandsInFlight: 0,
  });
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
  const tip = useTip();

  const acceptSnapshot = useCallback((snap: DashboardViewSnapshot) => {
    const state = dashboard.current;
    const { revision } = snap.overview;
    const detail = snap.detail?.platform === state.platform ? snap.detail : null;
    // 切页会在同一版本请求另一份明细，迟到响应只能补充当前页的数据。
    if (revision < state.revision) return;
    if (revision === state.revision && (!detail || detail.platform === state.loadedPlatform))
      return;
    state.revision = revision;
    state.loadedPlatform = detail?.platform ?? null;
    setSnapshot({ overview: snap.overview, detail });
    setError("");
  }, []);

  const pullLatest = useCallback(async () => {
    const state = dashboard.current;
    if (state.pulling) return;
    state.pulling = true;
    try {
      while (
        state.listening &&
        !document.hidden &&
        !state.commandsInFlight &&
        (state.revision < 0 ||
          state.revision < state.notifiedRevision ||
          state.platform !== state.loadedPlatform)
      ) {
        const platform = state.platform;
        try {
          acceptSnapshot(await invoke<DashboardViewSnapshot>("get_snapshot", { platform }));
        } catch (err) {
          if (state.platform === platform) {
            setError(String(err));
            break;
          }
        }
      }
    } finally {
      state.pulling = false;
    }
  }, [acceptSnapshot]);

  const runDashboardCommand = useCallback(
    async (
      command: "refresh_now" | "save_preferences" | "save_pricing" | "reset_pricing",
      args?: Record<string, unknown>
    ) => {
      const state = dashboard.current;
      state.commandsInFlight++;
      try {
        const snap = await invoke<DashboardViewSnapshot>(command, {
          ...args,
          platform: state.platform,
        });
        acceptSnapshot(snap);
        return snap.overview;
      } finally {
        state.commandsInFlight--;
        pullLatest();
      }
    },
    [acceptSnapshot, pullLatest]
  );

  const enabledPlatforms = useMemo(
    () => resolveEnabledPlatforms(data?.preferences.enabled_platforms),
    [data?.preferences.enabled_platforms]
  );
  const isPlatformView = view !== "overview" && view !== "live" && view !== "models";
  const requestedPlatform = isPlatformView && enabledPlatforms.includes(view) ? view : null;
  const effectiveView: NavView = isPlatformView ? (requestedPlatform ?? "overview") : view;
  const loadingDetail = requestedPlatform !== null && detail?.platform !== requestedPlatform;
  const effectivePlatform: PlatformFilter =
    platform !== "all" && !enabledPlatforms.includes(platform) ? "all" : platform;

  useLayoutEffect(() => {
    const state = dashboard.current;
    state.platform = requestedPlatform;
    if (state.loadedPlatform && state.loadedPlatform !== requestedPlatform) {
      state.loadedPlatform = null;
      setSnapshot((prev) => prev && { overview: prev.overview, detail: null });
    }
    pullLatest();
  }, [pullLatest, requestedPlatform]);

  useEffect(() => {
    mainCanvasRef.current?.scrollTo({ top: 0 });
  }, [effectiveView]);

  useLayoutEffect(() => {
    const btn = navBtnRefs.current[effectiveView];
    if (!btn) return;
    const animate = navMeasuredRef.current;
    navMeasuredRef.current = true;
    setNavPill({ top: btn.offsetTop, height: btn.offsetHeight, ready: true, animate });
  }, [effectiveView, enabledPlatforms]);

  useEffect(() => {
    return () => {
      if (themeTimerRef.current) window.clearTimeout(themeTimerRef.current);
    };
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
    localStorage.setItem(THEME_STORAGE_KEY, theme);
  }, [theme, isDark]);

  useEffect(() => {
    let active = true;
    const state = dashboard.current;

    isAutostartEnabled()
      .then((v) => {
        if (active) setAutostart(v);
      })
      .catch(() => {});

    const unlistenPromise = listen<number>("usage-updated", (event) => {
      if (!active) return;
      state.notifiedRevision = Math.max(state.notifiedRevision, event.payload);
      pullLatest();
    });
    const startPulling = () => {
      if (!active) return;
      state.listening = true;
      pullLatest();
    };
    void unlistenPromise.then(startPulling, startPulling);

    const onVisible = () => {
      if (!document.hidden) pullLatest();
    };
    document.addEventListener("visibilitychange", onVisible);

    const unlistenNavPromise = listen<string>("navigate-view", (event) => {
      if (!active) return;
      const target = event.payload as NavView;
      if (target in VIEW_TITLES) {
        setView(target);
      }
    });

    return () => {
      active = false;
      state.listening = false;
      document.removeEventListener("visibilitychange", onVisible);
      void unlistenPromise.then(
        (fn) => fn(),
        () => {}
      );
      unlistenNavPromise.then((fn) => fn());
    };
  }, [pullLatest]);

  const handleManualRefresh = useCallback(async () => {
    if (refreshing) return;
    setRefreshing(true);
    try {
      await runDashboardCommand("refresh_now");
    } catch (e) {
      setError(String(e));
    } finally {
      setRefreshing(false);
    }
  }, [refreshing, runDashboardCommand]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!e.metaKey && !e.ctrlKey) return;
      if (BASE_SHORTCUTS[e.key]) {
        e.preventDefault();
        setView(BASE_SHORTCUTS[e.key]);
      } else if ((e.key >= "4" && e.key <= "9") || e.key === "0") {
        const idx = e.key === "0" ? 6 : Number(e.key) - 4;
        const target = enabledPlatforms[idx];
        if (target) {
          e.preventDefault();
          setView(target);
        }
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
  }, [handleManualRefresh, isDark, enabledPlatforms]);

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

  const handleSavePreferences = async (patch: PreferencesPatch) => {
    await runDashboardCommand("save_preferences", { patch });
  };

  const handleSavePricing = async (pricing: PricingTable) => {
    const snap = await runDashboardCommand("save_pricing", { pricing });
    return snap.pricing;
  };

  const handleResetPricing = async () => {
    const snap = await runDashboardCommand("reset_pricing");
    return snap.pricing;
  };

  const unpricedCount = data
    ? enabledPlatforms.reduce(
        (sum, pid) => sum + Object.keys(data.summary.unpriced[pid] || {}).length,
        0
      )
    : 0;

  const live = data?.live;
  const enabledTodayTokens = live
    ? enabledPlatforms.reduce((sum, p) => sum + (live.today_tokens_by_platform[p] || 0), 0)
    : 0;
  const enabledTodayCost = live
    ? enabledPlatforms.reduce((sum, p) => sum + (live.today_by_platform[p] || 0), 0)
    : 0;
  const enabledTodayReqs = live
    ? enabledPlatforms.reduce((sum, p) => sum + (live.today_requests_by_platform[p] || 0), 0)
    : 0;
  const todayTokTot = Math.max(1, enabledTodayTokens);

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
              className={`nav-item ${effectiveView === id ? "active" : ""}`}
              onClick={() => setView(id)}
            >
              <span>{label}</span>
              {id === "live" && live && enabledTodayReqs > 0 && (
                <span className="nav-item-val num">{fmtInt(enabledTodayReqs)}</span>
              )}
            </button>
          ))}

          <div className="nav-section">平台</div>
          {enabledPlatforms.map((pid) => {
            const pm = PLATFORM_META[pid];
            const todayTok = live?.today_tokens_by_platform[pid] || 0;
            return (
              <button
                key={pid}
                ref={(el) => {
                  navBtnRefs.current[pid] = el;
                }}
                type="button"
                className={`nav-item ${effectiveView === pid ? "active" : ""}`}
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
            {...tip.bind(
              <TipCard
                title="今日汇总"
                rows={[
                  { label: "API 等价费用", value: fmtUSD(enabledTodayCost) },
                  { label: "API 请求", value: `${fmtInt(enabledTodayReqs)} 次` },
                ]}
              />
            )}
          >
            <div className="sf-label">
              <span>今日 Token</span>
            </div>
            <div className="sf-amount">
              <AnimatedNumber value={enabledTodayTokens} formatter={(v) => fmtTok(v)} />
            </div>
            <div className="sf-meter">
              {enabledPlatforms
                .filter((p) => live.today_tokens_by_platform[p] > 0)
                .map((p) => (
                  <span
                    key={p}
                    style={{
                      width: `${(live.today_tokens_by_platform[p] / todayTokTot) * 100}%`,
                      background: PLATFORM_META[p].cssVar,
                    }}
                  />
                ))}
            </div>
          </button>
        )}
      </aside>

      <div className="workspace">
        <header className="topbar" data-tauri-drag-region>
          <div className="topbar-inner" data-tauri-drag-region>
            <div className="topbar-title" data-tauri-drag-region>
              <span>{VIEW_TITLES[effectiveView]}</span>
            </div>

            <div className="topbar-actions">
              {data && error && (
                <button
                  type="button"
                  className="topbar-alert"
                  onClick={handleManualRefresh}
                  {...tip.bind(<TipLine label="刷新失败，点击重试" sub={error} />, {
                    variant: "compact",
                    placement: "bottom",
                  })}
                >
                  <span className="warn-dot" />
                  刷新失败
                </button>
              )}
              {data && unpricedCount > 0 && (
                <button
                  type="button"
                  className="topbar-alert num"
                  onClick={() => setSettingsOpen(true)}
                  {...tip.bind("存在未录入单价的模型，点击补录以计入 API 等价费用", {
                    variant: "compact",
                    placement: "bottom",
                  })}
                >
                  <span className="warn-dot" />
                  {unpricedCount} 个未定价
                </button>
              )}
              <button
                type="button"
                className="icon-btn"
                onClick={handleManualRefresh}
                {...tip.bind(
                  <TipLine
                    label="立即刷新"
                    shortcut="⌘R"
                    sub={data ? `最近扫描 ${data.generated_at.slice(11)}` : undefined}
                  />,
                  { variant: "compact", placement: "bottom" }
                )}
                aria-label="刷新"
              >
                <RefreshCw size={14} className={refreshing ? "spin" : ""} />
              </button>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setTheme(isDark ? "light" : "dark")}
                {...tip.bind(<TipLine label="切换浅色 / 深色" shortcut="⌘D" />, {
                  variant: "compact",
                  placement: "bottom",
                })}
                aria-label="切换主题"
              >
                {isDark ? <Sun size={14} /> : <Moon size={14} />}
              </button>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setSettingsOpen(true)}
                {...tip.bind(<TipLine label="设置与单价" shortcut="⌘," />, {
                  variant: "compact",
                  placement: "bottom",
                })}
                aria-label="设置"
              >
                <Settings size={14} />
              </button>
            </div>
          </div>
        </header>

        <main className="main-canvas" ref={mainCanvasRef}>
          {error && (!data || loadingDetail) ? (
            <div style={{ maxWidth: 420, margin: "120px auto", textAlign: "center" }}>
              <div style={{ fontWeight: 600, marginBottom: 8 }}>无法读取本地会话记录</div>
              <div className="text-muted" style={{ fontSize: 13, marginBottom: 16 }}>
                {error}
              </div>
              <button type="button" className="btn btn-primary" onClick={handleManualRefresh}>
                重新扫描
              </button>
            </div>
          ) : !data || loadingDetail ? (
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
              <div className="text-ink2" style={{ fontSize: 13 }}>
                {data ? "正在读取平台明细…" : "正在读取本地记录…"}
              </div>
            </div>
          ) : (
            <div key={effectiveView} className="view-enter">
              {effectiveView === "overview" && (
                <OverviewView
                  data={data}
                  range={range}
                  onRangeChange={setRange}
                  platform={effectivePlatform}
                  onPlatformChange={setPlatform}
                  onNavigate={(v) => setView(v as NavView)}
                />
              )}
              {effectiveView === "live" && (
                <LiveView data={data} onNavigate={(v) => setView(v as NavView)} />
              )}
              {effectiveView === "models" && (
                <ModelsView
                  data={data}
                  range={range}
                  onRangeChange={setRange}
                  platform={effectivePlatform}
                  onPlatformChange={setPlatform}
                  viewMode={modelsViewMode}
                  onViewModeChange={setModelsViewMode}
                />
              )}
              {effectiveView === "antigravity" && detail?.platform === "antigravity" && (
                <AntigravityView
                  detail={detail.data}
                  onOpenModels={(r) => openModelsFor("antigravity", r)}
                />
              )}
              {effectiveView === "claude" && detail?.platform === "claude" && (
                <ClaudeView detail={detail.data} onOpenModels={(r) => openModelsFor("claude", r)} />
              )}
              {effectiveView === "codex" && detail?.platform === "codex" && (
                <CodexView detail={detail.data} onOpenModels={(r) => openModelsFor("codex", r)} />
              )}
              {effectiveView === "dsh" && detail?.platform === "dsh" && (
                <DshView detail={detail.data} onOpenModels={(r) => openModelsFor("dsh", r)} />
              )}
              {(detail?.platform === "grok" ||
                detail?.platform === "kimi" ||
                detail?.platform === "minimax") &&
                effectiveView === detail.platform && (
                  <ThinkingAgentView
                    platform={detail.platform}
                    detail={detail.data}
                    onOpenModels={(r) => openModelsFor(detail.platform, r)}
                  />
                )}
              {effectiveView === "zcode" && detail?.platform === "zcode" && (
                <ZcodeView detail={detail.data} onOpenModels={(r) => openModelsFor("zcode", r)} />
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
