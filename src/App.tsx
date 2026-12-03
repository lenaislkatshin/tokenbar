import { useCallback, useEffect, useRef, useState } from "react";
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
  PlatformId,
  PricingTable,
  RangeKey,
} from "./types";
import { ALL_PLATFORMS, fmtInt, fmtTok, fmtUSD, PLATFORM_META } from "./utils/format";
import { AnimatedNumber } from "./components/AnimatedNumber";
import { OverviewView } from "./views/OverviewView";
import { LiveView } from "./views/LiveView";
import { ModelsView } from "./views/ModelsView";
import { PlansView } from "./views/PlansView";
import { AntigravityView } from "./views/AntigravityView";
import { CodexView } from "./views/CodexView";
import { ClaudeView } from "./views/ClaudeView";
import { ZcodeView } from "./views/ZcodeView";
import { DshView } from "./views/DshView";
import { SettingsModal, ThemeChoice } from "./views/SettingsModal";

type NavView =
  | "overview"
  | "live"
  | "models"
  | "plans"
  | "antigravity"
  | "codex"
  | "claude"
  | "zcode"
  | "dsh";

const VIEW_SHORTCUTS: Record<string, NavView> = {
  "1": "overview",
  "2": "live",
  "3": "models",
  "4": "plans",
  "5": "antigravity",
  "6": "codex",
  "7": "claude",
  "8": "zcode",
  "9": "dsh",
};

const VIEW_TITLES: Record<NavView, string> = {
  overview: "总览",
  live: "实时动态",
  models: "模型账单",
  plans: "套餐测算",
  antigravity: "Antigravity",
  codex: "Codex",
  claude: "Claude Code",
  zcode: "Zcode",
  dsh: "DeepSeek Harness",
};

function resolveTheme(choice: ThemeChoice): "light" | "dark" {
  if (choice === "light" || choice === "dark") return choice;
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

export function App() {
  const [data, setData] = useState<DashboardSnapshot | null>(null);
  const [error, setError] = useState<string>("");
  const [view, setView] = useState<NavView>("overview");
  const [range, setRange] = useState<RangeKey>("all");
  const [platform, setPlatform] = useState<"all" | PlatformId>("all");
  const [refreshing, setRefreshing] = useState(false);
  const [freshUpdate, setFreshUpdate] = useState(false);
  const [recentDelta, setRecentDelta] = useState<number>(0);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [autostart, setAutostart] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [theme, setTheme] = useState<ThemeChoice>(() => {
    const saved = localStorage.getItem("tokenbar-theme") as ThemeChoice | null;
    return saved || "system";
  });

  const flashTimer = useRef<number | null>(null);
  const deltaTimer = useRef<number | null>(null);
  const lastTodayTokRef = useRef<number | null>(null);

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
    const apply = () => {
      document.documentElement.setAttribute("data-theme", resolveTheme(theme));
    };
    apply();
    localStorage.setItem("tokenbar-theme", theme);
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [theme]);

  useEffect(() => {
    const id = window.setInterval(() => setNowMs(Date.now()), 5000);
    return () => window.clearInterval(id);
  }, []);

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
      setNowMs(Date.now());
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
      setNowMs(Date.now());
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
        setTheme((prev) => (resolveTheme(prev) === "dark" ? "light" : "dark"));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [handleManualRefresh]);

  const handleToggleAutostart = async () => {
    try {
      if (autostart) {
        await disableAutostart();
        setAutostart(false);
      } else {
        await enableAutostart();
        setAutostart(true);
      }
    } catch (e) {
      console.error("autostart error", e);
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
  };

  const handleResetPricing = async () => {
    const snap = await invoke<DashboardSnapshot>("reset_pricing");
    setData(snap);
    noteUpdate(snap.live.today_tokens);
  };

  const unpricedCount = data
    ? Object.keys(data.summary.meta.ag_unpriced || {}).length +
      Object.keys(data.summary.meta.cx_unpriced || {}).length +
      Object.keys(data.summary.meta.cl_unpriced || {}).length +
      Object.keys(data.summary.meta.zc_unpriced || {}).length +
      Object.keys(data.summary.meta.dsh_unpriced || {}).length
    : 0;

  const isDark = resolveTheme(theme) === "dark";
  const live = data?.live;
  const todayTokTot = Math.max(1, live?.today_tokens || 0);
  const topbarRange = (() => {
    if (!data) return "";
    if (view === "antigravity" || view === "codex" || view === "claude" || view === "zcode" || view === "dsh") {
      const detail = data[view];
      return detail.first_day ? `${detail.first_day} – ${detail.today}` : "";
    }
    return `${data.summary.range_start} – ${data.summary.range_end}`;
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
              ["plans", "套餐测算"],
            ] as [NavView, string][]
          ).map(([id, label]) => (
            <button
              key={id}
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
                type="button"
                className={`nav-item ${view === pid ? "active" : ""}`}
                onClick={() => setView(pid)}
              >
                <span className="nav-item-left">
                  <span className="swatch-bar" style={{ background: pm.cssVar }} />
                  {pm.navName}
                </span>
                <span className="nav-item-val num">
                  {todayTok > 0 ? fmtTok(todayTok) : ""}
                </span>
              </button>
            );
          })}
        </nav>

        {live && (
          <button
            type="button"
            className="sidebar-foot"
            onClick={() => setView("live")}
            title="查看今日实时动态"
          >
            <div className="sf-label">
              <span>今日 Token</span>
              <span className="num">{live.today_date.slice(5)}</span>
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
            <div className="sf-meta num">
              {fmtUSD(live.today_cost)} · {fmtInt(live.today_requests)} 次请求
            </div>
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
              {data && (
                <span className={`sync-status ${recentDelta > 0 ? "num" : "mono"} ${freshUpdate || recentDelta > 0 ? "fresh" : ""}`}>
                  <span className="status-dot" />
                  {recentDelta > 0
                    ? `+${fmtTok(recentDelta)}`
                    : data.generated_at.slice(11)}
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
                {unpricedCount > 0 && <span className="badge-dot" />}
              </button>
            </div>
          </div>
        </header>

        <main className="main-canvas">
          {error && !data ? (
            <div style={{ maxWidth: 420, margin: "120px auto", textAlign: "center" }}>
              <div style={{ fontWeight: 600, marginBottom: 8 }}>无法读取本地会话记录</div>
              <div style={{ color: "var(--muted)", fontSize: 12.5, marginBottom: 16 }}>{error}</div>
              <button type="button" className="btn btn-primary" onClick={handleManualRefresh}>
                重新扫描
              </button>
            </div>
          ) : !data ? (
            <div
              style={{
                height: "100%",
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                justifyContent: "center",
                gap: 10,
                color: "var(--muted)",
              }}
            >
              <RefreshCw size={18} className="spin" />
              <div style={{ fontSize: 13, color: "var(--ink-2)" }}>正在读取本地记录…</div>
            </div>
          ) : (
            <>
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
                <LiveView
                  data={data}
                  nowMs={nowMs}
                  onNavigate={(v) => setView(v as NavView)}
                />
              )}
              {view === "models" && (
                <ModelsView
                  data={data}
                  range={range}
                  onRangeChange={setRange}
                  platform={platform}
                  onPlatformChange={setPlatform}
                />
              )}
              {view === "plans" && <PlansView data={data} />}
              {view === "antigravity" && <AntigravityView data={data} />}
              {view === "codex" && <CodexView data={data} />}
              {view === "claude" && <ClaudeView data={data} />}
              {view === "zcode" && <ZcodeView data={data} />}
              {view === "dsh" && <DshView data={data} />}
            </>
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
