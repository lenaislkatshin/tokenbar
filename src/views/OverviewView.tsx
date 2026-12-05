import { useMemo, useState } from "react";
import { ArrowRight } from "lucide-react";
import { DashboardSnapshot, PlatformFilter, PlatformId, RangeKey } from "../types";
import {
  aggregateDailyToMonthly,
  aggregateDailyToWeekly,
  ALL_PLATFORMS,
  DailySeriesPoint,
  fmtInt,
  fmtPct,
  fmtTok,
  fmtUSD,
  fmtUSDCompact,
  PLATFORM_META,
  STACK_ORDER,
} from "../utils/format";
import { AnimatedNumber } from "../components/AnimatedNumber";
import { buildPlatformFilterOptions, ModelLogo, PlatformLogo } from "../components/PlatformLogo";
import { SegmentedControl } from "../components/SegmentedControl";
import { Sparkline } from "../components/Sparkline";
import { ChartBin, StackedBarChart } from "../components/StackedBarChart";
import {
  assignModelColors,
  TokenBreakdownPane,
  TrendGrain,
  trendTitleOf,
} from "../components/AgentAnalytics";

type TrendMetric = "tok" | "cost" | "n";
type TopModelMetric = "tok" | "cost";

interface OverviewViewProps {
  data: DashboardSnapshot;
  range: RangeKey;
  onRangeChange: (r: RangeKey) => void;
  platform: PlatformFilter;
  onPlatformChange: (p: PlatformFilter) => void;
  onNavigate: (view: string) => void;
}

const CHART_SERIES = STACK_ORDER.map((p) => ({
  key: p,
  label: PLATFORM_META[p].name,
  color: PLATFORM_META[p].cssVar,
  glyph: p,
}));

export function OverviewView({
  data,
  range,
  onRangeChange,
  platform,
  onPlatformChange,
  onNavigate,
}: OverviewViewProps) {
  const [chartMode, setChartMode] = useState<TrendGrain>("daily");
  const [metric, setMetric] = useState<TrendMetric>("tok");
  const [topModelMetric, setTopModelMetric] = useState<TopModelMetric>("tok");

  const S = data.summary;
  const activePids = useMemo<PlatformId[]>(
    () => (platform === "all" ? ALL_PLATFORMS : [platform]),
    [platform]
  );

  const filteredDaily = useMemo(() => {
    if (range === "today") return S.daily.filter((r) => r.d === S.today_date);
    if (range === "week") return S.daily.filter((r) => r.d >= S.week_start);
    if (range === "d30") return S.daily.filter((r) => r.d >= S.d30_start);
    if (range === "d90") return S.daily.filter((r) => r.d >= S.d90_start);
    return S.daily;
  }, [S, range]);

  const agg = useMemo(() => {
    const zero = () => ({
      n: 0,
      in: 0,
      cr: 0,
      cw: 0,
      out: 0,
      cost: 0,
      ci: 0,
      ccr: 0,
      ccw: 0,
      co: 0,
    });
    const byP: Record<PlatformId, ReturnType<typeof zero>> = {
      antigravity: zero(),
      codex: zero(),
      claude: zero(),
      zcode: zero(),
      dsh: zero(),
    };
    const tot = zero();
    let activeDays = 0;

    for (const row of filteredDaily) {
      let dayN = 0;
      for (const p of activePids) {
        const b = row[p];
        dayN += b.n;
        byP[p].n += b.n;
        byP[p].in += b.in;
        byP[p].cr += b.cr;
        byP[p].cw += b.cw;
        byP[p].out += b.out;
        byP[p].cost += b.cost;
        byP[p].ci += b.ci;
        byP[p].ccr += b.ccr;
        byP[p].ccw += b.ccw;
        byP[p].co += b.co;

        tot.n += b.n;
        tot.in += b.in;
        tot.cr += b.cr;
        tot.cw += b.cw;
        tot.out += b.out;
        tot.cost += b.cost;
        tot.ci += b.ci;
        tot.ccr += b.ccr;
        tot.ccw += b.ccw;
        tot.co += b.co;
      }
      if (dayN > 0) activeDays++;
    }

    let sessions = 0;
    for (const p of activePids) {
      sessions += S.sessions[p]?.[range] || 0;
    }
    return { byP, tot, activeDays, sessions };
  }, [filteredDaily, activePids, S.sessions, range]);

  const sparklines = useMemo(() => {
    const tail = S.daily.slice(-14);
    const tokOf = (b: { in: number; cr: number; cw: number; out: number }) =>
      b.in + b.cr + b.cw + b.out;
    return {
      antigravity: tail.map((r) => tokOf(r.antigravity)),
      codex: tail.map((r) => tokOf(r.codex)),
      claude: tail.map((r) => tokOf(r.claude)),
      zcode: tail.map((r) => tokOf(r.zcode)),
      dsh: tail.map((r) => tokOf(r.dsh)),
    };
  }, [S.daily]);

  const trendBins: ChartBin[] = useMemo(() => {
    const dailyPoints: DailySeriesPoint[] = filteredDaily.map((r) => {
      const values: Record<string, number> = {};
      let total = 0;
      for (const p of STACK_ORDER) {
        if (!activePids.includes(p)) {
          values[p] = 0;
          continue;
        }
        const b = r[p];
        const v = metric === "cost" ? b.cost : metric === "n" ? b.n : b.in + b.cr + b.cw + b.out;
        values[p] = v;
        total += v;
      }
      return { iso: r.d, values, total };
    });

    if (chartMode === "weekly") return aggregateDailyToWeekly(dailyPoints);
    if (chartMode === "monthly") return aggregateDailyToMonthly(dailyPoints);
    return dailyPoints.map((d) => ({
      label: d.iso.slice(5),
      fullLabel: d.iso,
      values: d.values,
      total: d.total,
    }));
  }, [chartMode, metric, filteredDaily, activePids]);

  const formatAxis = (v: number) =>
    metric === "cost" ? fmtUSDCompact(v) : metric === "tok" ? fmtTok(v) : fmtInt(v);
  const formatVal = (v: number) =>
    metric === "cost" ? fmtUSD(v) : metric === "tok" ? fmtTok(v) : fmtInt(v);

  const t = agg.tot;
  const totalTok = t.in + t.cr + t.cw + t.out;
  const rawIn = t.in + t.cr + t.cw;
  const cacheHit = rawIn > 0 ? (t.cr / rawIn) * 100 : 0;
  const dayAvgTok = agg.activeDays > 0 ? totalTok / agg.activeDays : 0;
  const dayAvgCost = agg.activeDays > 0 ? t.cost / agg.activeDays : 0;
  const tokSum = Math.max(1, totalTok);
  const costSum = Math.max(1e-9, t.cost);

  const { topModels, topModelColorMap, maxModelVal } = useMemo(() => {
    const list = [...(S.models[range] || [])]
      .filter((m) => activePids.includes(m.platform))
      .sort((a, b) =>
        topModelMetric === "tok"
          ? b.in + b.cr + b.cw + b.out - (a.in + a.cr + a.cw + a.out)
          : b.cost - a.cost
      )
      .slice(0, 5);
    const { colorMap } = assignModelColors(
      list.map((m) => ({
        key: `${m.platform}-${m.model}`,
        label: m.model,
        modelName: m.model,
        platform: m.platform,
      })),
      "antigravity"
    );
    const maxVal = Math.max(
      1e-9,
      ...list.map((m) => (topModelMetric === "tok" ? m.in + m.cr + m.cw + m.out : m.cost))
    );
    return { topModels: list, topModelColorMap: colorMap, maxModelVal: maxVal };
  }, [S.models, range, activePids, topModelMetric]);

  const topModelTotal = topModelMetric === "tok" ? tokSum : costSum;
  const platformOptions = useMemo(() => buildPlatformFilterOptions(), []);

  return (
    <div className="sheet">
      <div className="filter-bar">
        <SegmentedControl<RangeKey>
          ariaLabel="时间范围"
          variant="tabs"
          value={range}
          onChange={onRangeChange}
          options={[
            { value: "all", label: `全部 (${S.days}天)` },
            { value: "d90", label: "90 天" },
            { value: "d30", label: "30 天" },
            { value: "week", label: "7 天" },
            { value: "today", label: "今日" },
          ]}
        />
        <SegmentedControl<PlatformFilter>
          ariaLabel="平台筛选"
          variant="tabs"
          value={platform}
          onChange={onPlatformChange}
          options={platformOptions}
        />
      </div>

      <section className="band band-tight">
        <div className="hero-ledger">
          <div className="hero-lead">
            <div className="kicker">总 Token 消耗</div>
            <div className="figure-xl">
              <AnimatedNumber value={totalTok} formatter={(v) => fmtTok(v)} />
            </div>
            <div className="sub-facts num">
              <span>
                活跃 <strong>{agg.activeDays}</strong> / {filteredDaily.length} 天
              </span>
              <span>
                日均 <strong>{fmtTok(dayAvgTok)}</strong>
              </span>
              <span>
                均次 <strong>{t.n ? fmtTok(totalTok / t.n) : "0"}</strong>
              </span>
            </div>
          </div>

          <div className="kpi-columns">
            <div className="kpi-col">
              <span className="kpi-label">API 等价费用</span>
              <span className="kpi-val">
                <AnimatedNumber value={t.cost} formatter={(v) => fmtUSD(v)} />
              </span>
              <span className="kpi-sub num">日均 {fmtUSD(dayAvgCost)}</span>
            </div>
            <div className="kpi-col">
              <span className="kpi-label">API 请求</span>
              <span className="kpi-val">
                <AnimatedNumber value={t.n} formatter={fmtInt} />
              </span>
              <span className="kpi-sub num">{fmtInt(agg.sessions)} 会话</span>
            </div>
            <div className="kpi-col">
              <span className="kpi-label">缓存命中</span>
              <span className="kpi-val num">{cacheHit.toFixed(1)}%</span>
              <span className="kpi-sub num">输出 {fmtTok(t.out)}</span>
            </div>
          </div>
        </div>

        <div className="proportion-ruler">
          {STACK_ORDER.filter((pid) => {
            const b = agg.byP[pid];
            return activePids.includes(pid) && b.in + b.cr + b.cw + b.out > 0;
          }).map((pid) => {
            const b = agg.byP[pid];
            const tok = b.in + b.cr + b.cw + b.out;
            return (
              <span
                key={pid}
                style={{
                  width: `${Math.max(0.4, (tok / tokSum) * 100)}%`,
                  background: PLATFORM_META[pid].cssVar,
                }}
              />
            );
          })}
        </div>

        <div className="ledger-cols-5">
          {ALL_PLATFORMS.map((pid) => {
            const pm = PLATFORM_META[pid];
            const b = agg.byP[pid];
            const selected = activePids.includes(pid);
            const tok = b.in + b.cr + b.cw + b.out;
            const share = selected ? (tok / tokSum) * 100 : 0;
            const sessCnt = S.sessions[pid]?.[range] || 0;

            return (
              <div className="lcol" key={pid}>
                <button
                  type="button"
                  className="plat-strip-btn"
                  style={{ width: "100%", padding: "5px 6px", opacity: selected ? 1 : 0.32 }}
                  onClick={() => onNavigate(pid)}
                  title={`查看 ${pm.name} 详情（右侧微折线为近 14 天 Token 走势）`}
                >
                  <div
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                      width: "100%",
                      gap: 4,
                    }}
                  >
                    <span className="inline-row truncate" style={{ fontSize: 12, fontWeight: 500 }}>
                      <PlatformLogo platform={pid} size={13} />
                      {pm.navName}
                    </span>
                    <span className="num text-muted" style={{ fontSize: 10.5, flexShrink: 0 }}>
                      {fmtPct(share)}
                    </span>
                  </div>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "flex-end",
                      justifyContent: "space-between",
                      width: "100%",
                      gap: 6,
                      marginTop: 2,
                    }}
                  >
                    <span
                      className="num"
                      style={{
                        fontFamily: "var(--display)",
                        fontSize: 18,
                        fontWeight: 600,
                        letterSpacing: "-0.022em",
                      }}
                    >
                      {fmtTok(tok)}
                    </span>
                    <Sparkline values={sparklines[pid]} color={pm.cssVar} width={52} height={18} />
                  </div>
                  <div
                    className="num text-muted"
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      width: "100%",
                      fontSize: 10.5,
                      marginTop: 2,
                    }}
                  >
                    <span>
                      {fmtInt(b.n)} 次 · {fmtInt(sessCnt)}
                    </span>
                    <span>{fmtUSD(b.cost)}</span>
                  </div>
                </button>
              </div>
            );
          })}
        </div>
      </section>

      <section className="band band-tight">
        <div className="band-head">
          <h2 className="band-title">{trendTitleOf(chartMode)}</h2>
          <div className="toolbar-row">
            <SegmentedControl<TrendGrain>
              value={chartMode}
              onChange={setChartMode}
              options={[
                { value: "daily", label: "按日" },
                { value: "weekly", label: "按周" },
                { value: "monthly", label: "按月" },
              ]}
            />
            <span className="seg-sep" />
            <SegmentedControl<TrendMetric>
              value={metric}
              onChange={setMetric}
              options={[
                { value: "tok", label: "Token" },
                { value: "cost", label: "费用" },
                { value: "n", label: "请求" },
              ]}
            />
          </div>
        </div>

        <StackedBarChart
          bins={trendBins}
          series={CHART_SERIES}
          formatAxis={formatAxis}
          formatValue={formatVal}
          height={224}
          maxVisibleBins={365}
          panMode="scrollbar"
          seriesNoun="平台"
          showLegend
        />
      </section>

      <section className="band">
        <div className="split-2">
          <TokenBreakdownPane
            platform={platform === "all" ? "neutral" : platform}
            totalTok={totalTok}
            totalCost={t.cost}
            parts={[
              { label: "输出", tok: t.out, cost: t.co, role: "output" },
              {
                label: "未缓存输入",
                tok: t.in + t.cw,
                cost: t.ci + t.ccw,
                role: "input",
                detail:
                  t.cw > 0
                    ? `常规输入 ${fmtTok(t.in)} (${fmtUSD(t.ci)}) · 缓存写 ${fmtTok(t.cw)} (${fmtUSD(t.ccw)})`
                    : undefined,
              },
              { label: "缓存读", tok: t.cr, cost: t.ccr, role: "cache_read" },
            ]}
          />

          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">主力模型</h2>
              <div className="inline-row">
                <SegmentedControl<TopModelMetric>
                  value={topModelMetric}
                  onChange={setTopModelMetric}
                  options={[
                    { value: "tok", label: "Token" },
                    { value: "cost", label: "费用" },
                  ]}
                />
                <span className="seg-sep" />
                <button type="button" className="link-btn" onClick={() => onNavigate("models")}>
                  全部账单 <ArrowRight size={12} />
                </button>
              </div>
            </div>
            {topModels.length === 0 ? (
              <div className="empty-note">暂无记录</div>
            ) : (
              <div className="rank-list" style={{ gap: 11 }}>
                {topModels.map((m) => {
                  const pm = PLATFORM_META[m.platform];
                  const mColor = topModelColorMap.get(`${m.platform}-${m.model}`) || pm.cssVar;
                  const mTok = m.in + m.cr + m.cw + m.out;
                  const val = topModelMetric === "tok" ? mTok : m.cost;
                  const pct = topModelTotal > 0 ? (val / topModelTotal) * 100 : 0;
                  const primaryStr = topModelMetric === "tok" ? fmtTok(mTok) : fmtUSD(m.cost);
                  const secondaryStr = topModelMetric === "tok" ? fmtUSD(m.cost) : fmtTok(mTok);
                  return (
                    <div className="rank-item" key={`${m.platform}-${m.model}`}>
                      <div className="rank-top">
                        <span className="rank-name">
                          <ModelLogo
                            model={m.model}
                            platform={m.platform}
                            size={13}
                            color={mColor}
                          />
                          <span className="truncate">{m.model}</span>
                        </span>
                        <span className="num rank-val-group">
                          <strong style={{ fontWeight: 600 }}>{primaryStr}</strong>
                          <span className="rank-share">{fmtPct(pct)}</span>
                          <span className="rank-secondary">{secondaryStr}</span>
                        </span>
                      </div>
                      <div className="hair-track hair-track-lg">
                        <div
                          className="hair-fill"
                          style={{
                            width: `${Math.max(1, (val / maxModelVal) * 100)}%`,
                            background: mColor,
                          }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      </section>
    </div>
  );
}
