import { useEffect, useRef, useState } from "react";
import { Plus, RotateCcw, Save, Trash2, X } from "lucide-react";
import { DashboardSnapshot, PlatformId, PreferencesPatch, PricingTable, TrayMode } from "../types";
import { ALL_PLATFORMS, PLATFORM_META, resolveEnabledPlatforms } from "../utils/format";
import { SegmentedControl } from "../components/SegmentedControl";
import { PlatformLogo } from "../components/PlatformLogo";
import { useTip } from "../components/Tooltip";

export type ThemeChoice = "system" | "light" | "dark";

interface SettingsModalProps {
  open: boolean;
  onClose: () => void;
  data: DashboardSnapshot;
  theme: ThemeChoice;
  onThemeChange: (t: ThemeChoice) => void;
  autostartEnabled: boolean;
  onToggleAutostart: () => Promise<void>;
  onSavePreferences: (patch: PreferencesPatch) => Promise<void>;
  onSavePricing: (pricing: PricingTable) => Promise<PricingTable>;
  onResetPricing: () => Promise<PricingTable>;
}

type PriceTab = "gemini" | "claude" | "openai" | "deepseek" | "grok" | "kimi" | "minimax" | "zcode";

const PLATFORM_TO_PRICE_TAB: Record<PlatformId, PriceTab> = {
  antigravity: "gemini",
  claude: "claude",
  codex: "openai",
  dsh: "deepseek",
  grok: "grok",
  kimi: "kimi",
  minimax: "minimax",
  zcode: "zcode",
};

function safeNonNeg(raw: string): number {
  const v = Number(raw);
  return Number.isFinite(v) && v >= 0 ? v : 0;
}

export function SettingsModal({
  open,
  onClose,
  data,
  theme,
  onThemeChange,
  autostartEnabled,
  onToggleAutostart,
  onSavePreferences,
  onSavePricing,
  onResetPricing,
}: SettingsModalProps) {
  const [priceTab, setPriceTab] = useState<PriceTab>("gemini");
  const [draft, setDraft] = useState<PricingTable>(() => structuredClone(data.pricing));
  const [saving, setSaving] = useState(false);
  const [newModelId, setNewModelId] = useState("");
  const [toast, setToast] = useState<{ text: string; isError?: boolean } | null>(null);
  const tip = useTip();
  const [rendered, setRendered] = useState(open);
  const [visible, setVisible] = useState(false);
  const [prevOpen, setPrevOpen] = useState(open);

  const toastTimerRef = useRef<number | null>(null);

  // 仅在抽屉由关到开时同步单价草稿，避免后台实时刷新冲掉正在编辑中的未保存内容
  if (open !== prevOpen) {
    setPrevOpen(open);
    if (open) {
      setDraft(structuredClone(data.pricing));
      setToast(null);
      setRendered(true);
    } else {
      setVisible(false);
    }
  }

  const showToast = (text: string, isError = false) => {
    setToast({ text, isError });
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToast(null), 2600);
  };

  useEffect(() => {
    return () => {
      if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    };
  }, []);

  useEffect(() => {
    if (open) {
      let raf2 = 0;
      const raf1 = requestAnimationFrame(() => {
        raf2 = requestAnimationFrame(() => setVisible(true));
      });
      return () => {
        cancelAnimationFrame(raf1);
        cancelAnimationFrame(raf2);
      };
    }
    const timer = window.setTimeout(() => setRendered(false), 240);
    return () => window.clearTimeout(timer);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!rendered) return null;

  const enabledPlatforms = resolveEnabledPlatforms(data.preferences.enabled_platforms);
  const enabledSet = new Set(enabledPlatforms);
  const enabledTabs = enabledPlatforms.map((pid) => PLATFORM_TO_PRICE_TAB[pid]);
  const activePriceTab: PriceTab = enabledTabs.includes(priceTab) ? priceTab : enabledTabs[0];

  const unpricedItems = enabledPlatforms.flatMap((pid) =>
    Object.entries(data.summary.unpriced[pid] || {}).map(([name, count]) => ({
      tab: PLATFORM_TO_PRICE_TAB[pid],
      name,
      count,
    }))
  );

  const handleToggleAutostartClick = async () => {
    try {
      await onToggleAutostart();
    } catch (e) {
      showToast(`自启设置失败：${String(e)}`, true);
    }
  };

  const handleTrayModeChange = async (mode: TrayMode) => {
    try {
      await onSavePreferences({ tray_mode: mode });
    } catch (e) {
      showToast(`顶栏设置失败：${String(e)}`, true);
    }
  };

  const handleTogglePlatform = async (pid: PlatformId) => {
    const isOn = enabledSet.has(pid);
    if (isOn && enabledPlatforms.length <= 1) return;
    const next = isOn
      ? enabledPlatforms.filter((p) => p !== pid)
      : ALL_PLATFORMS.filter((p) => enabledSet.has(p) || p === pid);
    try {
      await onSavePreferences({ enabled_platforms: next });
    } catch (e) {
      showToast(`平台设置失败：${String(e)}`, true);
    }
  };

  const handleSavePricing = async () => {
    setSaving(true);
    try {
      const updated = await onSavePricing(draft);
      setDraft(structuredClone(updated));
      showToast("已保存并重算");
    } catch (e) {
      showToast(`保存失败：${String(e)}`, true);
    } finally {
      setSaving(false);
    }
  };

  const handleReset = async () => {
    setSaving(true);
    try {
      const updated = await onResetPricing();
      setDraft(structuredClone(updated));
      showToast("已恢复默认单价");
    } catch (e) {
      showToast(`恢复失败：${String(e)}`, true);
    } finally {
      setSaving(false);
    }
  };

  const addModel = (tab: PriceTab, nameRaw: string) => {
    const name = nameRaw.trim();
    if (!name) return;
    setDraft((prev) => {
      const next = structuredClone(prev);
      if (tab === "gemini" && !next.gemini[name]) {
        next.gemini[name] = { input: 2.0, cache_read: 0.1, output: 10.0 };
      } else if (tab === "openai" && !next.openai[name]) {
        next.openai[name] = { input: 2.0, cache_read: 0.1, output: 10.0, long_ctx: 272000 };
      } else if (tab === "claude" && !next.claude[name]) {
        next.claude[name] = {
          display: name,
          input: 3.0,
          cache_write_5m: 3.75,
          cache_write_1h: 6.0,
          cache_read: 0.3,
          output: 15.0,
        };
      } else if (tab === "zcode") {
        const key = name.toLowerCase();
        if (!next.zcode[key]) next.zcode[key] = { input: 1.0, cache_read: 0.2, output: 3.0 };
      } else if (tab === "deepseek") {
        const key = name.toLowerCase();
        if (!next.deepseek[key])
          next.deepseek[key] = { input: 0.3, cache_read: 0.006, output: 1.2 };
      } else if (tab === "grok") {
        const key = name.toLowerCase();
        if (!next.grok[key]) next.grok[key] = { input: 2.0, cache_read: 0.5, output: 6.0 };
      } else if (tab === "kimi") {
        const key = name.toLowerCase();
        if (!next.kimi[key]) next.kimi[key] = { input: 2.0, cache_read: 0.2, output: 10.0 };
      } else if (tab === "minimax") {
        const key = name.toLowerCase();
        if (!next.minimax[key]) next.minimax[key] = { input: 0.3, cache_read: 0.05, output: 1.2 };
      }
      return next;
    });
    setPriceTab(tab);
    setNewModelId("");
  };

  const removeModel = (tab: PriceTab, name: string) => {
    setDraft((prev) => {
      const next = structuredClone(prev);
      delete next[tab][name];
      return next;
    });
  };

  const renderSimpleTable = (
    group: "gemini" | "zcode" | "deepseek" | "grok" | "kimi" | "minimax"
  ) => (
    <div className="table-wrap">
      <table>
        <thead>
          <tr>
            <th>模型</th>
            <th>输入</th>
            <th>缓存读</th>
            <th>输出</th>
            <th style={{ width: 28 }} />
          </tr>
        </thead>
        <tbody>
          {Object.entries(draft[group]).map(([name, r]) => (
            <tr key={name}>
              <td className={group === "gemini" ? undefined : "mono"} style={{ fontSize: 12 }}>
                {name}
              </td>
              <td>
                <input
                  type="number"
                  min="0"
                  step="0.05"
                  className="num price-input"
                  value={r.input}
                  onChange={(e) => {
                    const v = safeNonNeg(e.target.value);
                    setDraft((p) => {
                      const n = structuredClone(p);
                      n[group][name].input = v;
                      return n;
                    });
                  }}
                />
              </td>
              <td>
                <input
                  type="number"
                  min="0"
                  step="0.001"
                  className="num price-input"
                  value={r.cache_read}
                  onChange={(e) => {
                    const v = safeNonNeg(e.target.value);
                    setDraft((p) => {
                      const n = structuredClone(p);
                      n[group][name].cache_read = v;
                      return n;
                    });
                  }}
                />
              </td>
              <td>
                <input
                  type="number"
                  min="0"
                  step="0.1"
                  className="num price-input"
                  value={r.output}
                  onChange={(e) => {
                    const v = safeNonNeg(e.target.value);
                    setDraft((p) => {
                      const n = structuredClone(p);
                      n[group][name].output = v;
                      return n;
                    });
                  }}
                />
              </td>
              <td>
                <button
                  type="button"
                  className="icon-btn icon-btn-xs"
                  onClick={() => removeModel(group, name)}
                  {...tip.bind("移除此项（内置模型保存后将恢复默认值）")}
                  aria-label={`移除 ${name}`}
                >
                  <Trash2 size={11} />
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );

  return (
    <div className={`modal-backdrop ${visible ? "open" : ""}`} onClick={onClose}>
      <div className={`drawer ${visible ? "open" : ""}`} onClick={(e) => e.stopPropagation()}>
        <div className="drawer-head">
          <h2 style={{ margin: 0, fontSize: 15, fontWeight: 600 }}>设置与单价表</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="关闭">
            <X size={15} />
          </button>
        </div>

        <div className="drawer-body">
          <section style={{ display: "flex", flexDirection: "column", gap: 14 }}>
            <div className="setting-row">
              <div style={{ fontWeight: 500 }}>登录时自动启动</div>
              <button
                type="button"
                role="switch"
                aria-checked={autostartEnabled}
                className={`switch ${autostartEnabled ? "on" : ""}`}
                onClick={handleToggleAutostartClick}
                aria-label="登录时自动启动"
              />
            </div>

            <div className="setting-row">
              <div style={{ fontWeight: 500 }}>顶栏显示</div>
              <SegmentedControl<TrayMode>
                value={data.preferences.tray_mode === "icon_only" ? "icon_only" : "today"}
                onChange={handleTrayModeChange}
                options={[
                  { value: "today", label: "今日 Token" },
                  { value: "icon_only", label: "仅图标" },
                ]}
              />
            </div>

            <div className="setting-row">
              <div style={{ fontWeight: 500 }}>外观</div>
              <SegmentedControl<ThemeChoice>
                value={theme}
                onChange={onThemeChange}
                options={[
                  { value: "system", label: "跟随系统" },
                  { value: "light", label: "浅色" },
                  { value: "dark", label: "深色" },
                ]}
              />
            </div>
          </section>

          <hr className="drawer-divider" />

          <section style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ fontSize: 13, fontWeight: 500 }}>启用平台</div>
            <div className="agent-toggle-grid">
              {ALL_PLATFORMS.map((pid) => {
                const pm = PLATFORM_META[pid];
                const isOn = enabledSet.has(pid);
                const isLast = isOn && enabledPlatforms.length <= 1;
                return (
                  <div key={pid} className={`agent-toggle-row ${isOn ? "" : "is-off"}`}>
                    <span className="agent-toggle-name">
                      <PlatformLogo
                        platform={pid}
                        size={14}
                        color={isOn ? undefined : "var(--muted)"}
                      />
                      <span className="truncate">{pm.navName}</span>
                    </span>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={isOn}
                      disabled={isLast}
                      className={`switch ${isOn ? "on" : ""}`}
                      onClick={() => handleTogglePlatform(pid)}
                      {...tip.bind(isLast ? "至少保留一个启用平台" : undefined)}
                      aria-label={`启用 ${pm.navName}`}
                    />
                  </div>
                );
              })}
            </div>
          </section>

          <hr className="drawer-divider" />

          {unpricedItems.length > 0 && (
            <section className="unpriced-box">
              <div style={{ fontWeight: 600, fontSize: 12, color: "var(--warn)", marginBottom: 8 }}>
                {unpricedItems.length} 个未定价模型
              </div>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {unpricedItems.map((item) => (
                  <button
                    key={`${item.tab}-${item.name}`}
                    type="button"
                    className="btn"
                    style={{ fontSize: 12, padding: "3px 8px" }}
                    onClick={() => addModel(item.tab, item.name)}
                  >
                    <Plus size={12} />
                    {item.name} ({item.count})
                  </button>
                ))}
              </div>
            </section>
          )}

          <section style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div className="setting-row">
                <span style={{ fontSize: 13, fontWeight: 500 }}>单价（$/1M tokens）</span>
                <span className="num text-data-muted" style={{ fontSize: 11 }}>
                  核对 {draft.checked_on}
                </span>
              </div>
              <div className="tabs-rail">
                <SegmentedControl<PriceTab>
                  variant="tabs"
                  value={activePriceTab}
                  onChange={setPriceTab}
                  options={enabledPlatforms.map((pid) => ({
                    value: PLATFORM_TO_PRICE_TAB[pid],
                    label: PLATFORM_META[pid].short,
                    accentColor: PLATFORM_META[pid].cssVar,
                    icon: <PlatformLogo platform={pid} size={12} />,
                  }))}
                />
              </div>
            </div>

            {activePriceTab === "gemini" && renderSimpleTable("gemini")}
            {activePriceTab === "deepseek" && renderSimpleTable("deepseek")}
            {activePriceTab === "grok" && renderSimpleTable("grok")}
            {activePriceTab === "kimi" && renderSimpleTable("kimi")}
            {activePriceTab === "minimax" && renderSimpleTable("minimax")}
            {activePriceTab === "zcode" && renderSimpleTable("zcode")}

            {activePriceTab === "openai" && (
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>模型</th>
                      <th>输入</th>
                      <th>缓存读</th>
                      <th>输出</th>
                      <th
                        {...tip.bind(
                          "超过此上下文阈值（K tokens）按输入 2×、输出 1.5× 计费，0 为无阶梯"
                        )}
                      >
                        长窗K
                      </th>
                      <th style={{ width: 28 }} />
                    </tr>
                  </thead>
                  <tbody>
                    {Object.entries(draft.openai).map(([name, r]) => (
                      <tr key={name}>
                        <td className="mono" style={{ fontSize: 12 }}>
                          {name}
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.1"
                            className="num price-input"
                            value={r.input}
                            onChange={(e) => {
                              const v = safeNonNeg(e.target.value);
                              setDraft((p) => {
                                const n = structuredClone(p);
                                n.openai[name].input = v;
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.01"
                            className="num price-input"
                            value={r.cache_read}
                            onChange={(e) => {
                              const v = safeNonNeg(e.target.value);
                              setDraft((p) => {
                                const n = structuredClone(p);
                                n.openai[name].cache_read = v;
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.1"
                            className="num price-input"
                            value={r.output}
                            onChange={(e) => {
                              const v = safeNonNeg(e.target.value);
                              setDraft((p) => {
                                const n = structuredClone(p);
                                n.openai[name].output = v;
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="1"
                            className="num price-input price-input-sm"
                            value={Math.round((r.long_ctx || 0) / 1000)}
                            onChange={(e) => {
                              const v = Math.round(safeNonNeg(e.target.value)) * 1000;
                              setDraft((p) => {
                                const n = structuredClone(p);
                                n.openai[name].long_ctx = v;
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <button
                            type="button"
                            className="icon-btn icon-btn-xs"
                            onClick={() => removeModel("openai", name)}
                            {...tip.bind("移除此项（内置模型保存后将恢复默认值）")}
                            aria-label={`移除 ${name}`}
                          >
                            <Trash2 size={11} />
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}

            {activePriceTab === "claude" && (
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>模型 ID</th>
                      <th>输入</th>
                      <th>5m写</th>
                      <th>1h写</th>
                      <th>缓存读</th>
                      <th>输出</th>
                      <th style={{ width: 26 }} />
                    </tr>
                  </thead>
                  <tbody>
                    {Object.entries(draft.claude).map(([name, r]) => (
                      <tr key={name}>
                        <td className="mono" style={{ fontSize: 12 }}>
                          {name}
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.1"
                            className="num price-input price-input-sm"
                            value={r.input}
                            onChange={(e) => {
                              const v = safeNonNeg(e.target.value);
                              setDraft((p) => {
                                const n = structuredClone(p);
                                const cur = n.claude[name];
                                const oldIn = cur.input;
                                const sync5 = Math.abs(cur.cache_write_5m - oldIn * 1.25) < 1e-6;
                                const sync1 = Math.abs(cur.cache_write_1h - oldIn * 2.0) < 1e-6;
                                cur.input = v;
                                if (sync5) cur.cache_write_5m = Number((v * 1.25).toFixed(4));
                                if (sync1) cur.cache_write_1h = Number((v * 2.0).toFixed(4));
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.05"
                            className="num price-input price-input-sm"
                            value={r.cache_write_5m}
                            onChange={(e) => {
                              const v = safeNonNeg(e.target.value);
                              setDraft((p) => {
                                const n = structuredClone(p);
                                n.claude[name].cache_write_5m = v;
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.1"
                            className="num price-input price-input-sm"
                            value={r.cache_write_1h}
                            onChange={(e) => {
                              const v = safeNonNeg(e.target.value);
                              setDraft((p) => {
                                const n = structuredClone(p);
                                n.claude[name].cache_write_1h = v;
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.01"
                            className="num price-input price-input-sm"
                            value={r.cache_read}
                            onChange={(e) => {
                              const v = safeNonNeg(e.target.value);
                              setDraft((p) => {
                                const n = structuredClone(p);
                                n.claude[name].cache_read = v;
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.1"
                            className="num price-input price-input-sm"
                            value={r.output}
                            onChange={(e) => {
                              const v = safeNonNeg(e.target.value);
                              setDraft((p) => {
                                const n = structuredClone(p);
                                n.claude[name].output = v;
                                return n;
                              });
                            }}
                          />
                        </td>
                        <td>
                          <button
                            type="button"
                            className="icon-btn icon-btn-xs"
                            onClick={() => removeModel("claude", name)}
                            {...tip.bind("移除此项（内置模型保存后将恢复默认值）")}
                            aria-label={`移除 ${name}`}
                          >
                            <Trash2 size={11} />
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}

            <div style={{ display: "flex", gap: 8 }}>
              <input
                type="text"
                className="search-input"
                style={{ flex: 1, width: "auto" }}
                placeholder="新增模型名称…"
                value={newModelId}
                onChange={(e) => setNewModelId(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") addModel(activePriceTab, newModelId);
                }}
              />
              <button
                type="button"
                className="btn"
                onClick={() => addModel(activePriceTab, newModelId)}
              >
                <Plus size={13} /> 添加
              </button>
            </div>
          </section>
        </div>

        <div className="drawer-foot">
          <button type="button" className="btn" onClick={handleReset} disabled={saving}>
            <RotateCcw size={13} /> 恢复默认
          </button>
          <div className="inline-row" style={{ gap: 10 }}>
            {toast && (
              <span
                style={{
                  fontSize: 12,
                  color: toast.isError ? "var(--danger)" : "var(--live)",
                }}
              >
                {toast.text}
              </span>
            )}
            <button
              type="button"
              className="btn btn-primary"
              onClick={handleSavePricing}
              disabled={saving}
            >
              <Save size={13} /> {saving ? "保存中…" : "保存单价"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
