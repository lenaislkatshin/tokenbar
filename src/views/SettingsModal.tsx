import { useEffect, useState } from "react";
import { Plus, RotateCcw, Save, Trash2, X } from "lucide-react";
import { AppPreferences, DashboardSnapshot, PricingTable } from "../types";
import { WEEKDAY_LABELS } from "../utils/format";
import { SegmentedControl } from "../components/SegmentedControl";

export type ThemeChoice = "system" | "light" | "dark";

interface SettingsModalProps {
  open: boolean;
  onClose: () => void;
  data: DashboardSnapshot;
  theme: ThemeChoice;
  onThemeChange: (t: ThemeChoice) => void;
  autostartEnabled: boolean;
  onToggleAutostart: () => Promise<void>;
  onSavePreferences: (prefs: AppPreferences) => Promise<void>;
  onSavePricing: (pricing: PricingTable) => Promise<void>;
  onResetPricing: () => Promise<void>;
}

type PriceTab = "gemini" | "openai" | "claude" | "zcode" | "deepseek";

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
  const [savedToast, setSavedToast] = useState("");

  useEffect(() => {
    if (open) {
      setDraft(structuredClone(data.pricing));
      setSavedToast("");
    }
  }, [open, data.pricing]);

  if (!open) return null;

  const unpricedItems: { tab: PriceTab; name: string; count: number }[] = [
    ...Object.entries(data.summary.meta.ag_unpriced || {}).map(([name, count]) => ({
      tab: "gemini" as PriceTab,
      name,
      count,
    })),
    ...Object.entries(data.summary.meta.cx_unpriced || {}).map(([name, count]) => ({
      tab: "openai" as PriceTab,
      name,
      count,
    })),
    ...Object.entries(data.summary.meta.cl_unpriced || {}).map(([name, count]) => ({
      tab: "claude" as PriceTab,
      name,
      count,
    })),
    ...Object.entries(data.summary.meta.zc_unpriced || {}).map(([name, count]) => ({
      tab: "zcode" as PriceTab,
      name,
      count,
    })),
    ...Object.entries(data.summary.meta.dsh_unpriced || {}).map(([name, count]) => ({
      tab: "deepseek" as PriceTab,
      name,
      count,
    })),
  ];

  const handleSavePricing = async () => {
    setSaving(true);
    try {
      await onSavePricing(draft);
      setSavedToast("已保存并重算");
      setTimeout(() => setSavedToast(""), 2400);
    } finally {
      setSaving(false);
    }
  };

  const handleReset = async () => {
    setSaving(true);
    try {
      await onResetPricing();
      setSavedToast("已恢复默认单价");
      setTimeout(() => setSavedToast(""), 2400);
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
        if (!next.deepseek[key]) next.deepseek[key] = { input: 0.3, cache_read: 0.006, output: 1.2 };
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

  const numInputStyle: React.CSSProperties = {
    width: 56,
    padding: "3px 5px",
    borderRadius: 5,
    border: "1px solid var(--line-strong)",
    background: "var(--surface-elev)",
    textAlign: "right",
    fontSize: 11.5,
    outline: "none",
  };

  const renderSimpleTable = (group: "gemini" | "zcode" | "deepseek") => (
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
              <td className={group === "gemini" ? undefined : "mono"} style={group === "gemini" ? undefined : { fontSize: 11.5 }}>{name}</td>
              <td>
                <input
                  type="number"
                  min="0"
                  step="0.05"
                  className="num"
                  style={numInputStyle}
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
                  className="num"
                  style={numInputStyle}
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
                  className="num"
                  style={numInputStyle}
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
                  className="icon-btn"
                  style={{ width: 22, height: 22 }}
                  onClick={() => removeModel(group, name)}
                  title="移除此项（内置模型保存后将恢复默认值）"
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
    <div className="modal-backdrop" onClick={onClose}>
      <div className="drawer" onClick={(e) => e.stopPropagation()}>
        <div className="drawer-head">
          <h2 style={{ margin: 0, fontSize: 14.5, fontWeight: 600 }}>设置与单价表</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="关闭">
            <X size={15} />
          </button>
        </div>

        <div className="drawer-body">
          <section style={{ display: "flex", flexDirection: "column", gap: 14 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <div>
                <div style={{ fontWeight: 500 }}>登录时自动启动</div>
                <div style={{ fontSize: 11.5, color: "var(--muted)" }}>常驻顶部菜单栏</div>
              </div>
              <button
                type="button"
                className={`switch ${autostartEnabled ? "on" : ""}`}
                onClick={onToggleAutostart}
                aria-label="登录时自动启动"
              />
            </div>

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <div>
                <div style={{ fontWeight: 500 }}>顶栏显示</div>
                <div style={{ fontSize: 11.5, color: "var(--muted)" }}>菜单栏旁实时 Token</div>
              </div>
              <SegmentedControl<string>
                value={data.preferences.tray_mode}
                onChange={(mode) => onSavePreferences({ ...data.preferences, tray_mode: mode })}
                options={[
                  { value: "today", label: "今日" },
                  { value: "cur_week", label: "本周期" },
                  { value: "icon_only", label: "仅图标" },
                ]}
              />
            </div>

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <div>
                <div style={{ fontWeight: 500 }}>本周期起始日</div>
                <div style={{ fontSize: 11.5, color: "var(--muted)" }}>与订阅额度重置日对齐</div>
              </div>
              <select
                className="select-clean"
                value={data.preferences.cycle_start_weekday ?? 0}
                onChange={(e) =>
                  onSavePreferences({
                    ...data.preferences,
                    cycle_start_weekday: Number(e.target.value),
                  })
                }
              >
                {WEEKDAY_LABELS.map((lbl, idx) => (
                  <option key={lbl} value={idx}>
                    每{lbl}
                  </option>
                ))}
              </select>
            </div>

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <div>
                <div style={{ fontWeight: 500 }}>外观</div>
                <div style={{ fontSize: 11.5, color: "var(--muted)" }}>浅色 / 深色主题</div>
              </div>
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

          <hr style={{ border: 0, borderTop: "1px solid var(--line)", margin: 0 }} />

          {unpricedItems.length > 0 && (
            <section style={{ padding: "10px 12px", border: "1px solid var(--warn)", borderRadius: 7 }}>
              <div style={{ fontWeight: 600, fontSize: 12, color: "var(--warn)", marginBottom: 8 }}>
                {unpricedItems.length} 个未定价模型（Token 已计入，费用暂按 $0）
              </div>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {unpricedItems.map((item) => (
                  <button
                    key={`${item.tab}-${item.name}`}
                    type="button"
                    className="btn"
                    style={{ fontSize: 11.5, padding: "3px 8px" }}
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
              <span style={{ fontSize: 12, color: "var(--muted)" }}>
                单价（$/1M tokens · 核对 {draft.checked_on} · 仅保存改动项）
              </span>
              <SegmentedControl<PriceTab>
                value={priceTab}
                onChange={setPriceTab}
                options={[
                  { value: "gemini", label: "AG", accentColor: "var(--ag)" },
                  { value: "openai", label: "Codex", accentColor: "var(--cx)" },
                  { value: "claude", label: "Claude", accentColor: "var(--cl)" },
                  { value: "zcode", label: "Zcode", accentColor: "var(--zc)" },
                  { value: "deepseek", label: "DeepSeek", accentColor: "var(--dsh)" },
                ]}
              />
            </div>

            {priceTab === "gemini" && renderSimpleTable("gemini")}
            {priceTab === "zcode" && renderSimpleTable("zcode")}
            {priceTab === "deepseek" && renderSimpleTable("deepseek")}

            {priceTab === "openai" && (
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>模型</th>
                      <th>输入</th>
                      <th>缓存读</th>
                      <th>输出</th>
                      <th title="超过此上下文阈值（K tokens）按输入 2×、输出 1.5× 计费，0 为无阶梯">长窗K</th>
                      <th style={{ width: 28 }} />
                    </tr>
                  </thead>
                  <tbody>
                    {Object.entries(draft.openai).map(([name, r]) => (
                      <tr key={name}>
                        <td className="mono" style={{ fontSize: 11 }}>{name}</td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.1"
                            className="num"
                            style={numInputStyle}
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
                            className="num"
                            style={numInputStyle}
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
                            className="num"
                            style={numInputStyle}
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
                            className="num"
                            style={{ ...numInputStyle, width: 48 }}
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
                            className="icon-btn"
                            style={{ width: 22, height: 22 }}
                            onClick={() => removeModel("openai", name)}
                            title="移除此项（内置模型保存后将恢复默认值）"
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

            {priceTab === "claude" && (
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
                        <td className="mono" style={{ fontSize: 10.5 }}>{name}</td>
                        <td>
                          <input
                            type="number"
                            min="0"
                            step="0.1"
                            className="num"
                            style={{ ...numInputStyle, width: 48 }}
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
                            className="num"
                            style={{ ...numInputStyle, width: 48 }}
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
                            className="num"
                            style={{ ...numInputStyle, width: 48 }}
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
                            className="num"
                            style={{ ...numInputStyle, width: 48 }}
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
                            className="num"
                            style={{ ...numInputStyle, width: 48 }}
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
                            className="icon-btn"
                            style={{ width: 22, height: 22 }}
                            onClick={() => removeModel("claude", name)}
                            title="移除此项（内置模型保存后将恢复默认值）"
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
                  if (e.key === "Enter") addModel(priceTab, newModelId);
                }}
              />
              <button type="button" className="btn" onClick={() => addModel(priceTab, newModelId)}>
                <Plus size={13} /> 添加
              </button>
            </div>
          </section>
        </div>

        <div className="drawer-foot">
          <button type="button" className="btn" onClick={handleReset} disabled={saving}>
            <RotateCcw size={13} /> 恢复默认
          </button>
          <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
            {savedToast && <span style={{ fontSize: 12, color: "var(--live)" }}>{savedToast}</span>}
            <button type="button" className="btn btn-primary" onClick={handleSavePricing} disabled={saving}>
              <Save size={13} /> {saving ? "保存中…" : "保存单价"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
