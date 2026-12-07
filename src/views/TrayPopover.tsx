import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ArrowUpRight, Power, RefreshCw } from "lucide-react";
import { DashboardSnapshot, PlatformId, PreferencesPatch, TrayMode } from "../types";
import { fmtInt, fmtTok, fmtUSD, PLATFORM_META, resolveEnabledPlatforms } from "../utils/format";
import { PlatformLogo } from "../components/PlatformLogo";
import { TipLine, useTip } from "../components/Tooltip";

type ThemeChoice = "system" | "light" | "dark";

/** 面板内可重试的操作：首次读取快照、手动刷新、保存顶栏显示设置 */
type TrayAction = "load" | "refresh" | "save";

const FAILURE_LABEL: Record<TrayAction, string> = {
  load: "读取本地记录失败",
  refresh: "刷新失败",
  save: "顶栏显示设置保存失败",
};

interface TrayFailure {
  action: TrayAction;
  detail: string;
}

function readSavedTheme(): ThemeChoice {
  const saved = localStorage.getItem("tokenbar-theme");
  return saved === "light" || saved === "dark" || saved === "system" ? saved : "system";
}

/** 顶部菜单栏轻量账本面板：展示今日汇总与各平台明细，点击直达主面板对应视图 */
export function TrayPopover() {
  const [data, setData] = useState<DashboardSnapshot | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [savingMode, setSavingMode] = useState(false);
  const [failure, setFailure] = useState<TrayFailure | null>(null);
  const [theme, setTheme] = useState<ThemeChoice>(readSavedTheme);
  const [systemDark, setSystemDark] = useState(
    () => window.matchMedia("(prefers-color-scheme: dark)").matches
  );

  const revisionRef = useRef(-1);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const tip = useTip();

  const isDark = theme === "dark" || (theme === "system" && systemDark);

  const acceptSnapshot = useCallback((snap: DashboardSnapshot) => {
    if (snap.revision <= revisionRef.current) return;
    revisionRef.current = snap.revision;
    setData(snap);
    // 收到新快照说明读取已恢复；保存失败与数据无关，保留到重试成功
    setFailure((prev) => (prev && prev.action !== "save" ? null : prev));
  }, []);

  const clearFailure = (action: TrayAction) =>
    setFailure((prev) => (prev?.action === action ? null : prev));

  const loadSnapshot = useCallback(() => {
    invoke<DashboardSnapshot>("get_snapshot")
      .then(acceptSnapshot)
      .catch((e) => setFailure({ action: "load", detail: String(e) }));
  }, [acceptSnapshot]);

  useLayoutEffect(() => {
    const root = document.documentElement;
    root.classList.add("tray-mode");
    root.setAttribute("data-theme", isDark ? "dark" : "light");
    return () => {
      root.classList.remove("tray-mode");
    };
  }, [isDark]);

  // 跟随系统配色并在主窗口切换主题或面板重新聚焦时立即同步
  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onSystemChange = (e: MediaQueryListEvent) => setSystemDark(e.matches);
    const syncTheme = () => setTheme(readSavedTheme());
    const onStorage = (e: StorageEvent) => {
      if (e.key === "tokenbar-theme") syncTheme();
    };
    mq.addEventListener("change", onSystemChange);
    window.addEventListener("storage", onStorage);
    window.addEventListener("focus", syncTheme);
    return () => {
      mq.removeEventListener("change", onSystemChange);
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("focus", syncTheme);
    };
  }, []);

  useEffect(() => {
    let active = true;
    loadSnapshot();

    const unlistenPromise = listen<DashboardSnapshot>("usage-updated", (event) => {
      if (active) acceptSnapshot(event.payload);
    });

    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        invoke("hide_tray_popover").catch(() => {});
      }
    };
    window.addEventListener("keydown", onKey);

    return () => {
      active = false;
      window.removeEventListener("keydown", onKey);
      unlistenPromise.then((fn) => fn());
    };
  }, [acceptSnapshot, loadSnapshot]);

  // 按实际渲染高度动态贴合窗口，无滚动条也无底部留白
  useLayoutEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    let lastHeight = 0;
    const syncSize = () => {
      const h = Math.ceil(el.getBoundingClientRect().height);
      if (h > 0 && h !== lastHeight) {
        lastHeight = h;
        invoke("resize_tray_popover", { height: h }).catch(() => {});
      }
    };
    syncSize();
    const ro = new ResizeObserver(syncSize);
    ro.observe(el);
    return () => ro.disconnect();
  }, [data]);

  const enabledPlatforms = useMemo(
    () => resolveEnabledPlatforms(data?.preferences.enabled_platforms),
    [data?.preferences.enabled_platforms]
  );

  const live = data?.live;
  const rows = useMemo(
    () =>
      enabledPlatforms.map((pid) => ({
        pid,
        meta: PLATFORM_META[pid],
        tokens: live?.today_tokens_by_platform[pid] || 0,
        cost: live?.today_by_platform[pid] || 0,
        reqs: live?.today_requests_by_platform[pid] || 0,
      })),
    [enabledPlatforms, live]
  );

  const totalTokens = rows.reduce((sum, r) => sum + r.tokens, 0);
  const totalCost = rows.reduce((sum, r) => sum + r.cost, 0);
  const totalReqs = rows.reduce((sum, r) => sum + r.reqs, 0);
  const rulerDenom = Math.max(1, totalTokens);
  const showTodayInBar = data ? data.preferences.tray_mode !== "icon_only" : true;

  const openMain = (view?: string) => {
    tip.hide();
    invoke("open_main_window", { view: view ?? null }).catch(() => {});
  };

  const handleRefresh = async () => {
    if (refreshing) return;
    setRefreshing(true);
    try {
      const snap = await invoke<DashboardSnapshot>("refresh_now");
      acceptSnapshot(snap);
    } catch (e) {
      setFailure({ action: "refresh", detail: String(e) });
    } finally {
      setRefreshing(false);
    }
  };

  const handleToggleTrayMode = async () => {
    if (savingMode || !data) return;
    const nextMode: TrayMode = showTodayInBar ? "icon_only" : "today";
    const patch: PreferencesPatch = { tray_mode: nextMode };
    setSavingMode(true);
    try {
      const snap = await invoke<DashboardSnapshot>("save_preferences", { patch });
      acceptSnapshot(snap);
      clearFailure("save");
    } catch (e) {
      setFailure({ action: "save", detail: String(e) });
    } finally {
      setSavingMode(false);
    }
  };

  const retryFailure = () => {
    if (!failure) return;
    tip.hide();
    if (failure.action === "load") loadSnapshot();
    else if (failure.action === "refresh") handleRefresh();
    else handleToggleTrayMode();
  };

  const handleQuit = () => {
    tip.hide();
    invoke("quit_app").catch(() => {});
  };

  return (
    <div ref={rootRef} className="tray-popover">
      <div className="tray-head">
        <div className="tray-head-bar">
          <span className="tray-kicker">今日 Token</span>
          <div className="tray-head-right">
            {data && totalReqs > 0 && (
              <span className="tray-reqs num">{fmtInt(totalReqs)} 次请求</span>
            )}
            <button
              type="button"
              className="icon-btn tray-refresh-btn"
              onClick={handleRefresh}
              {...tip.bind(
                <TipLine
                  label="立即刷新"
                  sub={data ? `最近扫描 ${data.generated_at.slice(11)}` : undefined}
                />,
                { variant: "compact", placement: "bottom", align: "end" }
              )}
              aria-label="立即刷新"
            >
              <RefreshCw size={12.5} className={refreshing ? "spin" : ""} />
            </button>
          </div>
        </div>

        <button type="button" className="tray-figure-btn" onClick={() => openMain("live")}>
          <strong className="tray-figure num">{data ? fmtTok(totalTokens) : "…"}</strong>
          {data && <span className="tray-cost num">{fmtUSD(totalCost)}</span>}
        </button>

        <div className="tray-ruler" aria-hidden="true">
          {totalTokens > 0 &&
            rows
              .filter((r) => r.tokens > 0)
              .map((r) => (
                <span
                  key={r.pid}
                  style={{
                    width: `${Math.max(1.2, (r.tokens / rulerDenom) * 100)}%`,
                    background: r.meta.cssVar,
                  }}
                />
              ))}
        </div>
      </div>

      {failure && (
        <button
          type="button"
          className="tray-error"
          onClick={retryFailure}
          {...tip.bind(<TipLine label="点击重试" sub={failure.detail} />, {
            variant: "compact",
            placement: "bottom",
          })}
        >
          <span className="warn-dot" />
          <span className="truncate">{FAILURE_LABEL[failure.action]}</span>
          <span className="tray-error-retry">重试</span>
        </button>
      )}

      <div className="tray-list">
        {!data ? (
          <div className="tray-loading">
            {failure?.action === "load" ? "暂无数据" : "正在读取本地记录…"}
          </div>
        ) : (
          rows.map((r) => {
            const idle = r.tokens <= 0;
            return (
              <button
                key={r.pid}
                type="button"
                className={`tray-row ${idle ? "is-idle" : ""}`}
                onClick={() => openMain(r.pid as PlatformId)}
              >
                <span className="tray-row-plat">
                  <PlatformLogo
                    platform={r.pid}
                    size={13}
                    color={idle ? "var(--muted)" : undefined}
                  />
                  <span className="truncate">{r.meta.navName}</span>
                </span>
                <span className="tray-row-tok num">{idle ? "—" : fmtTok(r.tokens)}</span>
                <span className="tray-row-cost num">{idle ? "" : fmtUSD(r.cost)}</span>
              </button>
            );
          })
        )}
      </div>

      <div className="tray-pref">
        <span className="tray-pref-label">顶栏显示今日 Token</span>
        <button
          type="button"
          role="switch"
          aria-checked={showTodayInBar}
          aria-label="顶栏显示今日 Token"
          disabled={!data || savingMode}
          className={`switch switch-sm ${showTodayInBar ? "on" : ""}`}
          onClick={handleToggleTrayMode}
        />
      </div>

      <div className="tray-foot">
        <button type="button" className="tray-open-btn" onClick={() => openMain()}>
          <span>打开主面板</span>
          <ArrowUpRight size={13} />
        </button>
        <button
          type="button"
          className="icon-btn tray-quit-btn"
          onClick={handleQuit}
          {...tip.bind("退出 TokenBar", { variant: "compact", placement: "top", align: "end" })}
          aria-label="退出 TokenBar"
        >
          <Power size={13} />
        </button>
      </div>
    </div>
  );
}
