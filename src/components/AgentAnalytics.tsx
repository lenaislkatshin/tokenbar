import { ArrowRight } from "lucide-react";
import { PlatformId, RangeKey } from "../types";
import { AnimatedNumber } from "./AnimatedNumber";
import { BrandGlyph, ModelLogo, PlatformLogo } from "./PlatformLogo";
import { ChartBin, ChartSeriesDef } from "./StackedBarChart";
import {
  addDaysIso,
  aggregateDailyToMonthly,
  aggregateDailyToWeekly,
  calcTps,
  DailySeriesPoint,
  detectModelFamily,
  fmtDuration,
  fmtDurationShort,
  fmtInt,
  fmtLatency,
  fmtPct,
  fmtTok,
  fmtTps,
  fmtUSD,
  pickFamilyShade,
} from "../utils/format";

export type DetailRangeId = "all" | "90" | "30" | "7" | "1";

export function toSummaryRange(r: DetailRangeId): RangeKey {
  if (r === "90") return "d90";
  if (r === "30") return "d30";
  if (r === "7") return "week";
  if (r === "1") return "today";
  return "all";
}

const PROMPT_HISTO_BUCKETS = [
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

/** 按模型家族同色系阶度为全部模型分配颜色，保留完整系列供悬浮提示与聚焦 */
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
    const glyph: BrandGlyph = fam === "antigravity" ? "gemini" : fam;
    colorMap.set(m.key, color);
    series.push({ key: m.key, label: m.label, color, glyph });
  });

  return { colorMap, series };
}

export type TrendGrain = "daily" | "weekly" | "monthly";

export function trendTitleOf(grain: TrendGrain): string {
  if (grain === "monthly") return "按月趋势";
  if (grain === "weekly") return "按周趋势";
  return "每日趋势";
}

/** 构建单平台按模型堆叠（或按提问/时长单系列）的按日/按周/按月趋势数据 */
export function buildAgentTrendBins(params: {
  firstDay: string;
  dayCount: number;
  minDay: number;
  grain: TrendGrain;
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

  const days: DailySeriesPoint[] = [];
  for (let d = minDay; d < dayCount; d++) {
    let values: Record<string, number>;
    let total: number;
    if (!useModelStack) {
      total = dailyTotal.get(d) || 0;
      values = { [fallbackSeries.key]: total };
    } else {
      const dayMap = dailyByModel.get(d);
      values = {};
      total = 0;
      if (dayMap) {
        for (const [k, v] of dayMap.entries()) {
          if (v <= 0) continue;
          values[k] = (values[k] || 0) + v;
          total += v;
        }
      }
    }
    days.push({ iso: addDaysIso(firstDay, d), values, total });
  }

  if (grain === "weekly") {
    return { bins: aggregateDailyToWeekly(days, true), series };
  }
  if (grain === "monthly") {
    return { bins: aggregateDailyToMonthly(days, true), series };
  }
  const bins: ChartBin[] = days
    .filter((day) => day.total > 0)
    .map((day) => ({
      label: day.iso.slice(5),
      fullLabel: day.iso,
      values: day.values,
      total: day.total,
    }));
  return { bins, series };
}

/** 单平台顶部紧凑摘要条 */
export function AgentSummaryRibbon({
  platform,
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
  platform: PlatformId;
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
            <PlatformLogo platform={platform} size={12} color={accentVar} />
            Token 消耗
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
            <span className="ribbon-sub num">
              日均 {fmtUSD(activeDays ? cost / activeDays : 0)}
            </span>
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

/** 效率与深度指标明细 */
export function EfficiencyList({
  totalTok,
  nonCachedIn,
  totalOut,
  totalCr,
  reqs,
  cost,
  prompts,
  sessionsCount,
  activeMin,
  cacheSavedUsd,
  tpsOut = 0,
  tpsMs = 0,
  decOut = 0,
  decMs = 0,
  ttftMs = 0,
  ttftN = 0,
}: {
  totalTok: number;
  /** 未命中缓存的输入总量（常规输入 + 缓存写） */
  nonCachedIn: number;
  totalOut: number;
  totalCr: number;
  reqs: number;
  cost: number;
  prompts: number;
  sessionsCount: number;
  activeMin: number;
  cacheSavedUsd: number;
  tpsOut?: number;
  tpsMs?: number;
  decOut?: number;
  decMs?: number;
  ttftMs?: number;
  ttftN?: number;
}) {
  const avgTokPerReq = reqs > 0 ? totalTok / reqs : 0;
  const avgCostPerReq = reqs > 0 ? cost / reqs : 0;
  const inToOut = totalOut > 0 ? (nonCachedIn + totalCr) / totalOut : 0;
  const outPct = totalTok > 0 ? (totalOut / totalTok) * 100 : 0;
  const activeHours = activeMin / 60;
  const tokPerHour = activeHours > 0.05 ? totalTok / activeHours : 0;
  const costPerHour = activeHours > 0.05 ? cost / activeHours : 0;
  const promptsPerSess = sessionsCount > 0 ? prompts / sessionsCount : 0;
  const tokPerSess = sessionsCount > 0 ? totalTok / sessionsCount : 0;
  const minPerSess = sessionsCount > 0 ? activeMin / sessionsCount : 0;
  const netSaved = Math.max(0, cacheSavedUsd);
  const savePct = cost + netSaved > 0 ? (netSaved / (cost + netSaved)) * 100 : 0;

  const e2eTps = calcTps(tpsOut, tpsMs);
  const decTps = calcTps(decOut, decMs);
  const avgTtft = ttftN > 0 ? ttftMs / ttftN : null;
  const speedSub =
    decTps !== null
      ? `解码 ${fmtTps(decTps, "none")}${avgTtft !== null ? ` · TTFT ${fmtLatency(avgTtft)}` : ""}`
      : "";

  const rows = [
    { label: "输出速度", val: fmtTps(e2eTps), sub: speedSub },
    {
      label: "均次上下文",
      val: fmtTok(avgTokPerReq),
      sub: reqs > 0 ? fmtUSD(avgCostPerReq, 3) : "",
    },
    {
      label: "输入 / 输出比",
      val: inToOut > 0 ? `${inToOut >= 10 ? Math.round(inToOut) : inToOut.toFixed(1)} : 1` : "—",
      sub: totalTok > 0 ? `输出 ${outPct.toFixed(1)}%` : "",
    },
    {
      label: "活跃吞吐",
      val: tokPerHour > 0 ? `${fmtTok(tokPerHour)}/h` : "—",
      sub: costPerHour > 0 ? `${fmtUSD(costPerHour)}/h` : "",
    },
    {
      label: "单会话深度",
      val: sessionsCount > 0 ? `${promptsPerSess.toFixed(1)} 轮` : "—",
      sub: sessionsCount > 0 ? `${fmtTok(tokPerSess)} · ${fmtDurationShort(minPerSess)}` : "",
    },
    {
      label: "缓存净省费",
      val: netSaved > 0.01 ? fmtUSD(netSaved) : "—",
      sub: netSaved > 0.01 ? `省 ${savePct.toFixed(0)}%` : "",
    },
  ];

  return (
    <div className="pane">
      <div className="band-head">
        <h2 className="band-title">效率与深度</h2>
      </div>
      <div className="kv-list">
        {rows.map((r) => (
          <div className="kv-row" key={r.label}>
            <span className="kv-label">{r.label}</span>
            <span className="kv-right num">
              <strong className="kv-val">{r.val}</strong>
              {r.sub && <span className="kv-sub">{r.sub}</span>}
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

export type TokenBreakdownRole = "output" | "input" | "cache_read";

export interface TokenBreakdownPart {
  label: string;
  tok: number;
  cost: number;
  role: TokenBreakdownRole;
  detail?: string;
}

const PLATFORM_VAR_PREFIX: Record<PlatformId | "neutral", string> = {
  antigravity: "ag",
  codex: "cx",
  claude: "cl",
  zcode: "zc",
  dsh: "dsh",
  neutral: "neu",
};

/** 按 Token 单价层级映射同色系阶度（输出最深、未缓存输入居中、缓存读最轻柔） */
function roleShadeVar(platform: PlatformId | "neutral", role: TokenBreakdownRole): string {
  const pre = PLATFORM_VAR_PREFIX[platform];
  switch (role) {
    case "output":
      return `var(--${pre}-1)`;
    case "input":
      return `var(--${pre}-2)`;
    case "cache_read":
      return `var(--${pre}-4)`;
  }
}

/** 模型条状排名面板（最多展示 6 行：<=6 项全展，>6 项展示 Top 5 + 其余 N 项汇总） */
export function ModelRankPane({
  models,
  rankBy,
  platform,
  limit = 5,
  onOpenFullRank,
}: {
  models: ModelRankItem[];
  rankBy: "tokens" | "cost" | "reqs";
  platform?: PlatformId;
  limit?: number;
  onOpenFullRank?: () => void;
}) {
  const valOf = (m: ModelRankItem) =>
    rankBy === "cost" ? m.cost : rankBy === "reqs" ? m.reqs : m.tok;

  const sorted = [...models].sort((a, b) => valOf(b) - valOf(a));
  const sumVal = Math.max(
    1e-9,
    sorted.reduce((acc, m) => acc + valOf(m), 0)
  );
  const maxVal = Math.max(1e-9, ...sorted.map(valOf));
  const hasOverflow = sorted.length > limit + 1;
  const shown = hasOverflow ? sorted.slice(0, limit) : sorted;
  const overflow = hasOverflow ? sorted.slice(limit) : [];
  const overflowItem: ModelRankItem | null = hasOverflow
    ? {
        key: "__overflow__",
        label: `其余 ${overflow.length} 项`,
        color: "var(--faint)",
        tok: overflow.reduce((a, m) => a + m.tok, 0),
        cost: overflow.reduce((a, m) => a + m.cost, 0),
        reqs: overflow.reduce((a, m) => a + m.reqs, 0),
      }
    : null;

  const renderRowInner = (m: ModelRankItem, isOverflow: boolean) => {
    const v = valOf(m);
    const share = (v / sumVal) * 100;
    const primaryStr =
      rankBy === "cost"
        ? fmtUSD(m.cost)
        : rankBy === "reqs"
          ? `${fmtInt(m.reqs)} 次`
          : fmtTok(m.tok);
    const secondaryStr = rankBy === "cost" ? fmtTok(m.tok) : fmtUSD(m.cost);

    return (
      <>
        <div className="rank-top">
          <span className={`rank-name ${isOverflow ? "text-muted" : ""}`}>
            {isOverflow ? (
              <span className="swatch-bar" style={{ background: m.color, height: 10 }} />
            ) : (
              <ModelLogo model={m.label} platform={platform} size={13} color={m.color} />
            )}
            <span className="truncate">{m.label}</span>
          </span>
          <span className="num rank-val-group">
            <strong
              style={{ fontWeight: isOverflow ? 500 : 600 }}
              className={isOverflow ? "text-ink2" : undefined}
            >
              {primaryStr}
            </strong>
            <span className="rank-share">{fmtPct(share)}</span>
            <span className="rank-secondary">{secondaryStr}</span>
          </span>
        </div>
        <div className="hair-track hair-track-lg">
          <div
            className="hair-fill"
            style={{ width: `${Math.max(1, (v / maxVal) * 100)}%`, background: m.color }}
          />
        </div>
      </>
    );
  };

  const renderedCount = shown.length + (overflowItem ? 1 : 0);
  // 满 6 行时随外层等高排布，并预留底边距让右侧底边略高于左侧日期文字
  const stretchToMatch = renderedCount >= limit + 1;

  return (
    <div className="pane pane-col">
      <div className="band-head">
        <h2 className="band-title">模型排名</h2>
        {onOpenFullRank && (
          <button type="button" className="link-btn" onClick={onOpenFullRank}>
            完整排名 <ArrowRight size={11} />
          </button>
        )}
      </div>
      {sorted.length === 0 ? (
        <div className="empty-note">暂无记录</div>
      ) : (
        <div
          className="rank-list"
          style={
            stretchToMatch
              ? { flex: 1, justifyContent: "space-between", gap: 6, paddingBottom: 18 }
              : { gap: 11 }
          }
        >
          {shown.map((m) => (
            <div className="rank-item" key={m.key}>
              {renderRowInner(m, false)}
            </div>
          ))}
          {overflowItem && (
            <button
              type="button"
              className="rank-item rank-item-link"
              onClick={onOpenFullRank}
              title={`点击在模型账单查看全部 ${sorted.length} 项`}
            >
              {renderRowInner(overflowItem, true)}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

/** Token 与费用双轨构成面板（同色系按单价分层） */
export function TokenBreakdownPane({
  platform,
  parts,
  totalTok,
  totalCost,
  metaNote,
}: {
  platform: PlatformId | "neutral";
  parts: TokenBreakdownPart[];
  totalTok: number;
  totalCost: number;
  metaNote?: string;
}) {
  const tokSum = Math.max(1, totalTok);
  const costSum = Math.max(1e-9, totalCost);
  const hasCost = totalCost > 0;
  const coloredParts = parts.map((p) => ({
    ...p,
    color: roleShadeVar(platform, p.role),
    tokPct: (p.tok / tokSum) * 100,
    costPct: hasCost ? (p.cost / costSum) * 100 : 0,
  }));

  // 五列固定轨道（名称 | Token | 占比 | 费用 | 占比），保证大额费用与百分比纵向对齐
  const gridCols = "minmax(76px, 1fr) 56px 40px 80px 40px";

  return (
    <div className="pane">
      <div className="band-head">
        <h2 className="band-title">Token 与费用构成</h2>
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 8, marginBottom: 14 }}>
        <div
          style={{ display: "grid", gridTemplateColumns: "34px 1fr", alignItems: "center", gap: 8 }}
        >
          <span className="text-muted" style={{ fontSize: 11 }}>
            Token
          </span>
          <div className="stack-bar">
            {coloredParts
              .filter((p) => p.tok > 0)
              .map((p) => (
                <div
                  key={p.label}
                  className="stack-seg"
                  style={{ width: `${p.tokPct}%`, background: p.color }}
                  title={`${p.label}：${fmtTok(p.tok)} (${fmtPct(p.tokPct)})${p.detail ? `\n${p.detail}` : ""}`}
                />
              ))}
          </div>
        </div>
        <div
          style={{ display: "grid", gridTemplateColumns: "34px 1fr", alignItems: "center", gap: 8 }}
        >
          <span className="text-muted" style={{ fontSize: 11 }}>
            费用
          </span>
          <div className="stack-bar">
            {hasCost &&
              coloredParts
                .filter((p) => p.cost > 0)
                .map((p) => (
                  <div
                    key={p.label}
                    className="stack-seg"
                    style={{ width: `${p.costPct}%`, background: p.color }}
                    title={`${p.label}：${fmtUSD(p.cost)} (${fmtPct(p.costPct)})${p.detail ? `\n${p.detail}` : ""}`}
                  />
                ))}
          </div>
        </div>
      </div>

      <div
        className="num text-muted"
        style={{
          display: "grid",
          gridTemplateColumns: gridCols,
          columnGap: 6,
          paddingBottom: 6,
          borderBottom: "1px solid var(--line)",
          fontSize: 10.5,
        }}
      >
        <span />
        <span className="text-right">Token</span>
        <span />
        <span className="text-right">费用</span>
        <span />
      </div>

      <div className="kv-list">
        {coloredParts.map((p) => (
          <div
            key={p.label}
            className="kv-row"
            title={p.detail}
            style={{
              display: "grid",
              gridTemplateColumns: gridCols,
              alignItems: "center",
              columnGap: 6,
            }}
          >
            <span className="inline-row text-ink2" style={{ whiteSpace: "nowrap" }}>
              <span className="swatch-bar" style={{ background: p.color, height: 10 }} />
              {p.label}
            </span>
            <strong className="num text-right" style={{ fontWeight: 600, whiteSpace: "nowrap" }}>
              {fmtTok(p.tok)}
            </strong>
            <span
              className="num text-right text-muted"
              style={{ fontSize: 11, whiteSpace: "nowrap" }}
            >
              {fmtPct(p.tokPct)}
            </span>
            <span className="num text-right text-ink2" style={{ whiteSpace: "nowrap" }}>
              {fmtUSD(p.cost)}
            </span>
            <span
              className="num text-right text-muted"
              style={{ fontSize: 11, whiteSpace: "nowrap" }}
            >
              {hasCost ? fmtPct(p.costPct) : "—"}
            </span>
          </div>
        ))}
      </div>

      {metaNote && (
        <div className="text-muted" style={{ marginTop: 8, fontSize: 11 }}>
          {metaNote}
        </div>
      )}
    </div>
  );
}

/** 会话轮次分布柱形图 */
export function SessionLengthChart({
  histo,
  sessionsCount,
  prompts,
  accentVar,
}: {
  histo: { label: string; count: number }[];
  sessionsCount: number;
  prompts?: number;
  accentVar: string;
}) {
  const maxHisto = Math.max(1, ...histo.map((h) => h.count));
  const topBucket = histo.reduce(
    (best, cur) => (cur.count > best.count ? cur : best),
    histo[0] || { label: "—", count: 0 }
  );
  const avgPrompts = sessionsCount > 0 && prompts !== undefined ? prompts / sessionsCount : null;

  return (
    <div className="pane pane-col">
      <div className="band-head">
        <h2 className="band-title">会话轮次分布</h2>
      </div>
      <div
        style={{
          display: "grid",
          gridTemplateColumns: `repeat(${histo.length}, 1fr)`,
          gap: 8,
          alignItems: "end",
          flex: 1,
          minHeight: 162,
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
            <span className="num text-muted" style={{ fontSize: 11, marginBottom: 4 }}>
              {b.count > 0 ? b.count : ""}
            </span>
            <div
              style={{
                width: "min(100%, 24px)",
                height: `${Math.max(2, (b.count / maxHisto) * 114)}px`,
                background: accentVar,
                borderRadius: "2px 2px 0 0",
                opacity: b.count > 0 ? 0.88 : 0.14,
              }}
            />
            <span className="num text-muted" style={{ fontSize: 10.5, marginTop: 6 }}>
              {b.label}
            </span>
          </div>
        ))}
      </div>
      {sessionsCount > 0 && (
        <div
          className="text-muted"
          style={{
            marginTop: 8,
            fontSize: 11.5,
            display: "flex",
            justifyContent: "space-between",
            gap: 10,
          }}
        >
          <span className="num">
            最常见：{topBucket.label} 轮（{fmtInt(topBucket.count)}）
          </span>
          {avgPrompts !== null && (
            <span className="num text-ink2">均 {avgPrompts.toFixed(1)} 轮/会话</span>
          )}
        </div>
      )}
    </div>
  );
}
