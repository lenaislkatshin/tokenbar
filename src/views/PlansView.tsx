import { useEffect, useState } from "react";
import { DashboardSnapshot, PlatformId } from "../types";
import { fmtUSD0, PLATFORM_META } from "../utils/format";

export function PlansView({ data }: { data: DashboardSnapshot }) {
  const meta = data.summary.meta;
  const planBase = Math.max(10, Math.round(data.preferences.monthly_plan_usd || 100));

  const clMax = Math.max(2000, Math.ceil((meta.cl_full_weeks_avg * 1.5) / 100) * 100);
  const cxMax = Math.max(1500, Math.ceil((Math.max(meta.cx_cur_week_cost, meta.cx_full_weeks_avg) * 1.5) / 50) * 50);
  const agMax = Math.max(600, Math.ceil((meta.ag_cur_week_cost * 1.5) / 50) * 50);

  const [claudeWk, setClaudeWk] = useState(() =>
    Math.min(clMax, Math.max(0, Math.round(meta.cl_full_weeks_avg)))
  );
  const [codexSpend, setCodexSpend] = useState(() =>
    Math.min(cxMax, Math.max(0, Math.round(meta.cx_cur_week_cost)))
  );
  const [codexPct, setCodexPct] = useState(50);
  const [agSpend, setAgSpend] = useState(() =>
    Math.min(agMax, Math.max(0, Math.round(meta.ag_cur_week_cost)))
  );
  const [agPct, setAgPct] = useState(50);
  const [util, setUtil] = useState(100);
  const [monthlyFee, setMonthlyFee] = useState(planBase);

  useEffect(() => {
    setMonthlyFee(planBase);
  }, [planBase]);

  const applyLivePreset = () => {
    setClaudeWk(Math.min(clMax, Math.max(0, Math.round(meta.cl_full_weeks_avg))));
    setCodexSpend(Math.min(cxMax, Math.max(0, Math.round(meta.cx_cur_week_cost))));
    setAgSpend(Math.min(agMax, Math.max(0, Math.round(meta.ag_cur_week_cost))));
    setUtil(100);
  };

  const wkPerMonth = 4.33;
  const items = (
    [
      {
        pid: "codex" as PlatformId,
        name: "Codex",
        wkCap: codexPct > 0 ? codexSpend / (codexPct / 100) : 0,
        note:
          meta.cx_full_weeks_avg > 0
            ? `完整周均 ${fmtUSD0(meta.cx_full_weeks_avg)}`
            : `本周期 ${fmtUSD0(meta.cx_cur_week_cost)}`,
      },
      {
        pid: "claude" as PlatformId,
        name: "Claude Max",
        wkCap: claudeWk,
        note:
          meta.cl_full_weeks_avg > 0
            ? `完整周均 ${fmtUSD0(meta.cl_full_weeks_avg)}`
            : "暂无完整周实测",
      },
      {
        pid: "antigravity" as PlatformId,
        name: "Antigravity",
        wkCap: agPct > 0 ? agSpend / (agPct / 100) : 0,
        note: `本周期 ${fmtUSD0(meta.ag_cur_week_cost)}`,
      },
    ] as const
  )
    .map((x) => {
      const mo = x.wkCap * wkPerMonth * (util / 100);
      return { ...x, mo, mult: monthlyFee > 0 ? mo / monthlyFee : 0 };
    })
    .sort((a, b) => b.mo - a.mo);

  return (
    <div className="sheet">
      <div className="filter-bar">
        <span className="band-meta num">
          同月费基准 ${monthlyFee} · 每月按 4.33 周折算（按本周期实耗 ÷ 官网周额度占比推算上限）
        </span>
        <div style={{ display: "flex", gap: 8 }}>
          <button type="button" className="btn" onClick={applyLivePreset}>
            载入本机实测
          </button>
          <button type="button" className="btn" onClick={() => setUtil(70)}>
            70% 利用率
          </button>
        </div>
      </div>

      {/* 三栏无框对比 */}
      <section className="band">
        <div className="ledger-cols-3">
          {items.map((it, rank) => {
            const pm = PLATFORM_META[it.pid];
            return (
              <div className="lcol" key={it.pid}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 7, fontWeight: 500 }}>
                    <span className="swatch-bar" style={{ background: pm.cssVar }} />
                    {it.name}
                  </span>
                  <span className="band-meta num">#{rank + 1}</span>
                </div>
                <div className="figure-xl" style={{ marginTop: 14 }}>
                  <span className="num">{it.mult.toFixed(1)}×</span>
                </div>
                <div className="band-meta num" style={{ marginTop: 6 }}>
                  月折合 <strong style={{ color: "var(--ink)" }}>{fmtUSD0(it.mo)}</strong>
                </div>
                <div style={{ marginTop: 16, paddingTop: 12, borderTop: "1px solid var(--line)", fontSize: 12, display: "flex", flexDirection: "column", gap: 6 }}>
                  <div style={{ display: "flex", justifyContent: "space-between" }}>
                    <span style={{ color: "var(--muted)" }}>周等价上限</span>
                    <span className="num">{fmtUSD0(it.wkCap)}</span>
                  </div>
                  <div style={{ display: "flex", justifyContent: "space-between" }}>
                    <span style={{ color: "var(--muted)" }}>本机对照</span>
                    <span className="num">{it.note}</span>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      </section>

      {/* 参数调节 */}
      <section className="band">
        <div className="band-head">
          <h2 className="band-title">参数调节</h2>
        </div>
        <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(240px, 1fr))", gap: "18px 28px" }}>
          <SliderField label="Claude 周耗" display={fmtUSD0(claudeWk)} min={0} max={clMax} step={10} value={claudeWk} onChange={setClaudeWk} />
          <SliderField label="Codex 本周期已耗" display={fmtUSD0(codexSpend)} min={0} max={cxMax} step={5} value={codexSpend} onChange={setCodexSpend} />
          <SliderField label="Codex 对应周额度" display={`${codexPct}%`} min={5} max={100} step={1} value={codexPct} onChange={setCodexPct} />
          <SliderField label="Antigravity 本周期已耗" display={fmtUSD0(agSpend)} min={0} max={agMax} step={5} value={agSpend} onChange={setAgSpend} />
          <SliderField label="Antigravity 对应周额度" display={`${agPct}%`} min={5} max={100} step={1} value={agPct} onChange={setAgPct} />
          <SliderField label="月均利用率" display={`${util}%`} min={30} max={100} step={5} value={util} onChange={setUtil} />
          <SliderField label="对比月费基准" display={`$${monthlyFee}`} min={20} max={300} step={10} value={monthlyFee} onChange={setMonthlyFee} />
        </div>
      </section>
    </div>
  );
}

function SliderField({
  label,
  display,
  min,
  max,
  step,
  value,
  onChange,
}: {
  label: string;
  display: string;
  min: number;
  max: number;
  step: number;
  value: number;
  onChange: (v: number) => void;
}) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <div style={{ display: "flex", justifyContent: "space-between", fontSize: 12.5 }}>
        <span style={{ color: "var(--ink-2)" }}>{label}</span>
        <strong className="num" style={{ fontWeight: 600 }}>{display}</strong>
      </div>
      <input type="range" min={min} max={max} step={step} value={value} onChange={(e) => onChange(Number(e.target.value))} />
    </div>
  );
}
