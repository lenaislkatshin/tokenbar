import { useState } from "react";
import { ArrowRight, ChevronDown, ChevronUp } from "lucide-react";
import { PlatformId } from "../types";
import { AnimatedNumber } from "./AnimatedNumber";
import { ChartBin, ChartSeriesDef } from "./StackedBarChart";
import {
  addDaysIso,
  detectModelFamily,
  fmtDuration,
  fmtDurationShort,
  fmtInt,
  fmtTok,
  fmtUSD,
  pickFamilyShade,
  weekdayFromIso,
} from "../utils/format";

export const PROMPT_HISTO_BUCKETS = [
  { label: "1", min: 1, max: 1 },
  { label: "2–3", min: 2, max: 3 },
  { label: "4–7", min: 4, max: 7 },
  { label: "8–15", min: 8, max: 15 },
  { label: "16–31", min: 16, max: 31 },
  { label: "32–63", min: 32, max: 63 },
  { label: "64+", min: 64, max: Infinity },
];

export function buildSessionHisto(
  sessions: { prompts: number }[],
  activeSessSet: Set<number> | null
): { label: string; count: number }[] {
  const histo = PROMPT_HISTO_BUCKETS.map((b) => ({ label: b.label, count: 0 }));
  sessions.forEach((s, idx) => {
    if (activeSessSet !== null && !activeSessSet.has(idx)) return;
    if (s.prompts <= 0) return;
    const bi = PROMPT_HISTO_BUCKETS.findIndex((b) => s.prompts >= b.min && s.prompts <= b.max);
    if (bi >= 0) histo[bi].count++;
  });
  return histo;
}

/** 按模型家族同色系阶度为全部模型分配颜色，保留完整系列供悬浮提示与展开聚焦 */
export function assignModelColors(
  orderedModels: { key: string; label: string; modelName?: string; platform?: PlatformId }[],
  fallbackPlatform: PlatformId
): { colorMap: Map<string, string>; series: ChartSeriesDef[] } {
  const families = orderedModels.map((m) =>
    detectModelFamily(m.modelName ?? m.label, m.platform ?? fallbackPlatform)
  );
  const familyTotals = new Map<PlatformId, number>();
  for (const f of families) {
    familyTotals.set(f, (familyTotals.get(f) || 0) + 1);
  }

  const familyCursor = new Map<PlatformId, number>();
  const colorMap = new Map<string, string>();
  const series: ChartSeriesDef[] = [];

  orderedModels.forEach((m, idx) => {
    const fam = families[idx];
    const rankInFam = familyCursor.get(fam) || 0;
    familyCursor.set(fam, rankInFam + 1);
    const color = pickFamilyShade(fam, rankInFam, familyTotals.get(fam) || 1);
    colorMap.set(m.key, color);
    series.push({ key: m.key, label: m.label, color });
  });

  return { colorMap, series };
}

/** 构建单平台按模型堆叠（或按提问/时长单系列）的按日/按周趋势数据 */
export function buildAgentTrendBins(params: {
  firstDay: string;
  dayCount: number;
  minDay: number;
  grain: "daily" | "weekly";
  byModel: boolean;
  dailyTotal: Map<number, number>;
  dailyByModel: Map<number, Map<string, number>>;
  modelSeries: ChartSeriesDef[];
  fallbackSeries: ChartSeriesDef;
}): { bins: ChartBin[]; series: ChartSeriesDef[] } {
  const {
    firstDay,
    dayCount,
    minDay,
    grain,
    byModel,
    dailyTotal,
    dailyByModel,
    modelSeries,
    fallbackSeries,
  } = params;

  const useModelStack = byModel && modelSeries.length > 0;
  const series = useModelStack ? modelSeries : [fallbackSeries];

  const mapDayValues = (d: number): { values: Record<string, number>; total: number } => {
    if (!useModelStack) {
      const v = dailyTotal.get(d) || 0;
      return { values: { [fallbackSeries.key]: v }, total: v };
    }
    const dayMap = dailyByModel.get(d);
    const values: Record<string, number> = {};
    let total = 0;
    if (dayMap) {
      for (const [k, v] of dayMap.entries()) {
        if (v <= 0) continue;
        values[k] = (values[k] || 0) + v;
        total += v;
      }
    }
    return { values, total };
  };

  const bins: ChartBin[] = [];
  if (grain === "daily") {
    for (let d = minDay; d < dayCount; d++) {
      const iso = addDaysIso(firstDay, d);
      const { values, total } = mapDayValues(d);
      bins.push({ label: iso.slice(5), fullLabel: iso, values, total });
    }
  } else {
    const wkMap = new Map<string, { full: string; values: Record<string, number>; total: number }>();
    for (let d = minDay; d < dayCount; d++) {
      const iso = addDaysIso(firstDay, d);
      const monIdx = d - weekdayFromIso(iso);
      const monIso = addDaysIso(firstDay, monIdx);
      const sunIso = addDaysIso(firstDay, monIdx + 6);
      const prev = wkMap.get(monIso) || {
        full: `周 ${monIso.slice(5)}–${sunIso.slice(5)}`,
        values: {},
        total: 0,
      };
      const dayRes = mapDayValues(d);
      for (const [k, v] of Object.entries(dayRes.values)) {
        prev.values[k] = (prev.values[k] || 0) + v;
      }
      prev.total += dayRes.total;
      wkMap.set(monIso, prev);
    }
    for (const [monIso, item] of Array.from(wkMap.entries()).sort((a, b) => a[0].localeCompare(b[0]))) {
      bins.push({
        label: monIso.slice(5),
        fullLabel: item.full,
        values: item.values,
        total: item.total,
      });
    }
  }

  return { bins, series };
}

/** 1. 单平台顶部紧凑摘要条（让趋势与活动日历稳居首屏） */
export function AgentSummaryRibbon({
  platformLabel,
  accentVar,
  totalTok,
  activeDays,
  cost,
  reqs,
  sessionsCount,
  prompts,
  activeMin,
  cacheHit,
  totalCr,
}: {
  platformLabel: string;
  accentVar: string;
  totalTok: number;
  activeDays: number;
  cost: number;
  reqs: number;
  sessionsCount: number;
  prompts: number;
  activeMin: number;
  cacheHit: number;
  totalCr: number;
}) {
  return (
    <section className="band band-compact">
      <div className="agent-ribbon">
        <div className="ribbon-lead">
          <span className="ribbon-kicker">
            <span className="swatch-bar" style={{ background: accentVar, height: 10 }} />
            {platformLabel} · Token
          </span>
          <div className="ribbon-figure">
            <AnimatedNumber value={totalTok} formatter={(v) => fmtTok(v)} />
          </div>
          <span className="ribbon-meta num">
            日均 {fmtTok(activeDays ? totalTok / activeDays : 0)} · {activeDays} 活跃天
          </span>
        </div>

        <div className="ribbon-cols">
          <div className="ribbon-col">
            <span className="ribbon-label">API 等价费用</span>
            <span className="ribbon-val num">{fmtUSD(cost)}</span>
            <span className="ribbon-sub num">日均 {fmtUSD(activeDays ? cost / activeDays : 0)}</span>
          </div>
          <div className="ribbon-col">
            <span className="ribbon-label">API 请求</span>
            <span className="ribbon-val num">{fmtInt(reqs)}</span>
            <span className="ribbon-sub num">{fmtInt(sessionsCount)} 会话</span>
          </div>
          <div className="ribbon-col">
            <span className="ribbon-label">提问与时长</span>
            <span className="ribbon-val num">{fmtInt(prompts)}</span>
            <span className="ribbon-sub num">{fmtDuration(activeMin)}</span>
          </div>
          <div className="ribbon-col">
            <span className="ribbon-label">缓存命中</span>
            <span className="ribbon-val num">{cacheHit.toFixed(1)}%</span>
            <span className="ribbon-sub num">缓存读 {fmtTok(totalCr)}</span>
          </div>
        </div>
      </div>
    </section>
  );
}

/** 2. 效率与深度指标明细（置于使用习惯区，与会话长度、平台特性并列） */
export function EfficiencyList({
  totalTok,
  totalIn,
  totalOut,
  totalCr,
  reqs,
  cost,
  prompts,
  sessionsCount,
  activeMin,
  cacheSavedUsd,
}: {
  totalTok: number;
  totalIn: number;
  totalOut: number;
  totalCr: number;
  reqs: number;
  cost: number;
  prompts: number;
  sessionsCount: number;
  activeMin: number;
  cacheSavedUsd: number;
}) {
  const avgTokPerReq = reqs > 0 ? totalTok / reqs : 0;
  const avgCostPerReq = reqs > 0 ? cost / reqs : 0;
  const inToOut = totalOut > 0 ? (totalIn + totalCr) / totalOut : 0;
  const outPct = totalTok > 0 ? (totalOut / totalTok) * 100 : 0;
  const activeHours = activeMin / 60;
  const tokPerHour = activeHours > 0.05 ? totalTok / activeHours : 0;
  const costPerHour = activeHours > 0.05 ? cost / activeHours : 0;
  const promptsPerSess = sessionsCount > 0 ? prompts / sessionsCount : 0;
  const tokPerSess = sessionsCount > 0 ? totalTok / sessionsCount : 0;
  const minPerSess = sessionsCount > 0 ? activeMin / sessionsCount : 0;
  const netSaved = Math.max(0, cacheSavedUsd);
  const savePct = cost + netSaved > 0 ? (netSaved / (cost + netSaved)) * 100 : 0;

  const rows = [
    {
      label: "均次上下文",
      val: fmtTok(avgTokPerReq),
      sub: fmtUSD(avgCostPerReq, 3),
    },
    {
      label: "输入 / 输出比",
      val: inToOut > 0 ? `${inToOut >= 10 ? Math.round(inToOut) : inToOut.toFixed(1)} : 1` : "—",
      sub: `输出 ${outPct.toFixed(1)}%`,
    },
    {
      label: "活跃吞吐",
      val: tokPerHour > 0 ? `${fmtTok(tokPerHour)}/h` : "—",
      sub: costPerHour > 0 ? `${fmtUSD(costPerHour)}/h` : "暂无时长",
    },
    {
      label: "单会话深度",
      val: sessionsCount > 0 ? `${promptsPerSess.toFixed(1)} 轮` : "—",
      sub: sessionsCount > 0 ? `${fmtTok(tokPerSess)} · ${fmtDurationShort(minPerSess)}` : "暂无会话",
    },
    {
      label: "缓存净省费",
      val: netSaved > 0.01 ? fmtUSD(netSaved) : "—",
      sub: netSaved > 0.01 ? `省 ${savePct.toFixed(0)}%` : "暂无净省",
    },
  ];

  return (
    <div className="pane">
      <div className="band-head">
        <h2 className="band-title">效率与深度</h2>
        <span className="band-meta num">{fmtInt(reqs)} 请求</span>
      </div>
      <div className="kv-list">
        {rows.map((r) => (
          <div className="kv-row" key={r.label}>
            <span className="kv-label">{r.label}</span>
            <span className="kv-right num">
              <strong className="kv-val">{r.val}</strong>
              <span className="kv-sub">{r.sub}</span>
            </span>
          </div>
        ))}
      </div>
    </div>
  );
}

export interface ModelRankItem {
  key: string;
  label: string;
  color: string;
  tok: number;
  cost: number;
  reqs: number;
}

export interface TokenBreakdownPart {
  label: string;
  tok: number;
  cost: number;
  color: string;
}

/** 3. 模型条状排名面板（置于每日趋势右侧，与堆叠图同色系联动对照） */
export function ModelRankPane({
  models,
  rankBy,
  limit = 6,
  onOpenTable,
}: {
  models: ModelRankItem[];
  rankBy: "tokens" | "cost" | "reqs";
  limit?: number;
  onOpenTable?: () => void;
}) {
  const [expanded, setExpanded] = useState(false);

  const valOf = (m: ModelRankItem) =>
    rankBy === "cost" ? m.cost : rankBy === "reqs" ? m.reqs : m.tok;

  const sorted = [...models].sort((a, b) => valOf(b) - valOf(a));
  const sumVal = Math.max(1e-9, sorted.reduce((acc, m) => acc + valOf(m), 0));
  const maxVal = Math.max(1e-9, ...sorted.map(valOf));
  const hasMore = sorted.length > limit;
  const shown = expanded ? sorted : sorted.slice(0, limit);

  const rankLabel =
    rankBy === "cost" ? "按费用" : rankBy === "reqs" ? "按请求" : "按 Token";

  return (
    <div className="pane">
      <div className="band-head">
        <div style={{ display: "inline-flex", alignItems: "baseline", gap: 8 }}>
          <h2 className="band-title">模型排名</h2>
          <span className="band-meta num">
            {rankLabel} · {sorted.length} 项
          </span>
        </div>
        {onOpenTable && (
          <button type="button" className="link-btn" onClick={onOpenTable}>
            账表 <ArrowRight size={11} />
          </button>
        )}
      </div>
      {sorted.length === 0 ? (
        <div style={{ color: "var(--muted)", fontSize: 12.5 }}>暂无记录</div>
      ) : (
        <>
          <div className="rank-list">
            {shown.map((m) => {
              const v = valOf(m);
              const share = (v / sumVal) * 100;
              const primaryStr =
                rankBy === "cost" ? fmtUSD(m.cost) : rankBy === "reqs" ? `${fmtInt(m.reqs)} 次` : fmtTok(m.tok);
              const secondaryStr =
                rankBy === "cost" ? fmtTok(m.tok) : fmtUSD(m.cost);
              return (
                <div className="rank-item" key={m.key}>
                  <div className="rank-top">
                    <span className="rank-name">
                      <span className="swatch-bar" style={{ background: m.color, height: 10 }} />
                      <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {m.label}
                      </span>
                    </span>
                    <span className="num" style={{ flexShrink: 0, display: "inline-flex", alignItems: "baseline", gap: 8 }}>
                      <strong style={{ fontWeight: 600 }}>{primaryStr}</strong>
                      <span style={{ color: "var(--muted)", fontSize: 11, width: 42, textAlign: "right" }}>
                        {share >= 0.1 ? `${share.toFixed(1)}%` : "<0.1%"}
                      </span>
                      <span style={{ color: "var(--muted)", fontSize: 11, minWidth: 62, textAlign: "right" }}>
                        {secondaryStr}
                      </span>
                    </span>
                  </div>
                  <div className="hair-track" style={{ height: 5 }}>
                    <div
                      className="hair-fill"
                      style={{ width: `${Math.max(1, (v / maxVal) * 100)}%`, background: m.color }}
                    />
                  </div>
                </div>
              );
            })}
          </div>
          {hasMore && (
            <div style={{ marginTop: 10 }}>
              <button
                type="button"
                className="legend-toggle"
                onClick={() => setExpanded((v) => !v)}
              >
                {expanded ? (
                  <>
                    <span>收起</span>
                    <ChevronUp size={11} />
                  </>
                ) : (
                  <>
                    <span className="num">展开全部 {sorted.length} 项</span>
                    <ChevronDown size={11} />
                  </>
                )}
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
}

/** 4. Token 构成面板（与星期 × 时段并排） */
export function TokenBreakdownPane({
  parts,
  totalTok,
  metaNote,
}: {
  parts: TokenBreakdownPart[];
  totalTok: number;
  metaNote?: string;
}) {
  const tokSum = Math.max(1, totalTok);

  return (
    <div className="pane">
      <div className="band-head">
        <h2 className="band-title">Token 构成</h2>
        <span className="band-meta num">
          {metaNote ? `${fmtTok(totalTok)} · ${metaNote}` : fmtTok(totalTok)}
        </span>
      </div>
      <div className="stack-bar" style={{ marginBottom: 14 }}>
        {parts
          .filter((p) => p.tok > 0)
          .map((p) => (
            <div
              key={p.label}
              className="stack-seg"
              style={{ width: `${(p.tok / tokSum) * 100}%`, background: p.color }}
            />
          ))}
      </div>
      <div className="kv-list">
        {parts.map((p) => (
          <div className="kv-row" key={p.label} style={{ fontSize: 12.5 }}>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 8, color: "var(--ink-2)" }}>
              <span className="swatch-bar" style={{ background: p.color, height: 10 }} />
              {p.label}
            </span>
            <span className="num" style={{ display: "inline-flex", alignItems: "baseline", gap: 8 }}>
              <strong style={{ fontWeight: 600 }}>{fmtTok(p.tok)}</strong>
              <span style={{ color: "var(--muted)", fontSize: 11, width: 44, textAlign: "right" }}>
                {((p.tok / tokSum) * 100).toFixed(1)}%
              </span>
              <span style={{ color: "var(--muted)", fontSize: 11, minWidth: 66, textAlign: "right" }}>
                {fmtUSD(p.cost)}
              </span>
            </span>
          </div>
        ))}
      </div>
    </div>
  );
}

/** 3. 会话长度分布（提问轮次柱形） */
export function SessionLengthChart({
  histo,
  sessionsCount,
  accentVar,
}: {
  histo: { label: string; count: number }[];
  sessionsCount: number;
  accentVar: string;
}) {
  const maxHisto = Math.max(1, ...histo.map((h) => h.count));
  return (
    <div className="pane">
      <div className="band-head">
        <h2 className="band-title">会话长度分布（提问数）</h2>
        <span className="band-meta num">{fmtInt(sessionsCount)} 会话</span>
      </div>
      <div
        style={{
          display: "grid",
          gridTemplateColumns: `repeat(${histo.length}, 1fr)`,
          gap: 8,
          alignItems: "end",
          height: 142,
          paddingTop: 10,
        }}
      >
        {histo.map((b) => (
          <div
            key={b.label}
            style={{
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              justifyContent: "flex-end",
              height: "100%",
            }}
          >
            <span className="num" style={{ fontSize: 11, color: "var(--muted)", marginBottom: 4 }}>
              {b.count > 0 ? b.count : ""}
            </span>
            <div
              style={{
                width: "min(100%, 24px)",
                height: `${Math.max(2, (b.count / maxHisto) * 94)}px`,
                background: accentVar,
                borderRadius: "2px 2px 0 0",
                opacity: b.count > 0 ? 0.88 : 0.14,
              }}
            />
            <span className="num" style={{ fontSize: 10.5, color: "var(--muted)", marginTop: 6 }}>
              {b.label}
            </span>
          </div>
        ))}
      </div>
    </div>
  );
}
