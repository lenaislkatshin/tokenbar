import { useMemo, useState } from "react";
import { ArrowRight } from "lucide-react";
import { DashboardSnapshot, PlatformId, RangeKey } from "../types";
import {
  addDaysIso,
  ALL_PLATFORMS,
  fmtInt,
  fmtTok,
  fmtUSD,
  fmtUSDCompact,
  PLATFORM_META,
  weekdayFromIso,
} from "../utils/format";
import { AnimatedNumber } from "../components/AnimatedNumber";
import { SegmentedControl } from "../components/SegmentedControl";
import { Sparkline } from "../components/Sparkline";
import { ChartBin, StackedBarChart } from "../components/StackedBarChart";
import { assignModelColors } from "../components/AgentAnalytics";

type PlatformFilter = "all" | PlatformId;
type ChartMode = "daily" | "weekly";
type TrendMetric = "tok" | "cost" | "n";
type BreakdownMode = "tok" | "cost";

interface OverviewViewProps {
  data: DashboardSnapshot;
  range: RangeKey;
  onRangeChange: (r: RangeKey) => void;
  platform: PlatformFilter;
  onPlatformChange: (p: PlatformFilter) => void;
  onNavigate: (view: string) => void;
}

const STACK_ORDER: PlatformId[] = ["claude", "codex", "antigravity", "zcode", "dsh"];

export function OverviewView({
  data,
  range,
  onRangeChange,
  platform,
  onPlatformChange,
  onNavigate,
}: OverviewViewProps) {
  const [chartMode, setChartMode] = useState<ChartMode>("daily");
  const [metric, setMetric] = useState<TrendMetric>("tok");
  const [breakdownMode, setBreakdownMode] = useState<BreakdownMode>("tok");

  const S = data.summary;
  const activePids: PlatformId[] = platform === "all" ? ALL_PLATFORMS : [platform];

  const rangeTitle: Record<RangeKey, string> = {
    all: `全量 ${S.days} 天`,
    d90: "近 90 天",
    d30: "近 30 天",
    week: "近 7 天",
    cur_week: `本周期 (${S.cur_week_start.slice(5)} 起)`,
    today: `今日 (${S.today_date.slice(5)})`,
  };

  const filteredDaily = useMemo(() => {
    if (range === "today") return S.daily.filter((r) => r.d === S.today_date);
    if (range === "cur_week") return S.daily.filter((r) => r.d >= S.cur_week_start);
    if (range === "week") return S.daily.filter((r) => r.d >= S.week_start);
    if (range === "d30") return S.daily.filter((r) => r.d >= S.d30_start);
    if (range === "d90") return S.daily.filter((r) => r.d >= S.d90_start);
    return S.daily;
  }, [S, range]);

  const agg = useMemo(() => {
    const zero = () => ({ n: 0, in: 0, cr: 0, cw: 0, out: 0, cost: 0, ci: 0, ccr: 0, ccw: 0, co: 0 });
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
    if (chartMode === "weekly") {
      // 直接基于当前筛选范围内的每日数据按自然周聚合，确保与顶部范围总计一致
      const wkMap = new Map<
        string,
        { label: string; fullLabel: string; values: Record<string, number>; total: number }
      >();
      for (const r of filteredDaily) {
        const dow = weekdayFromIso(r.d);
        const monIso = addDaysIso(r.d, -dow);
        const sunIso = addDaysIso(monIso, 6);
        let entry = wkMap.get(monIso);
        if (!entry) {
          const values: Record<string, number> = {};
          for (const p of STACK_ORDER) values[p] = 0;
          entry = {
            label: monIso.slice(5),
            fullLabel: `周 ${monIso.slice(5)}–${sunIso.slice(5)}`,
            values,
            total: 0,
          };
          wkMap.set(monIso, entry);
        }
        for (const p of STACK_ORDER) {
          if (!activePids.includes(p)) continue;
          const b = r[p];
          const v = metric === "cost" ? b.cost : metric === "n" ? b.n : b.in + b.cr + b.cw + b.out;
          entry.values[p] += v;
          entry.total += v;
        }
      }
      return Array.from(wkMap.entries())
        .sort((a, b) => a[0].localeCompare(b[0]))
        .map(([, v]) => v);
    }
    return filteredDaily.map((r) => {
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
      return { label: r.d.slice(5), fullLabel: r.d, values, total };
    });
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
  const curWeekTok =
    platform === "all"
      ? data.live.cur_week_tokens
      : data.live.cur_week_tokens_by_platform[platform];

  const breakdownParts =
    breakdownMode === "tok"
      ? [
          { label: "缓存读取", val: t.cr, color: "var(--cx)" },
          { label: "输出", val: t.out, color: "var(--cl)" },
          { label: "缓存写入", val: t.cw, color: "var(--ag)" },
          { label: "常规输入", val: t.in, color: "var(--muted)" },
        ]
      : [
          { label: "输出", val: t.co, color: "var(--cl)" },
          { label: "缓存读取", val: t.ccr, color: "var(--cx)" },
          { label: "缓存写入", val: t.ccw, color: "var(--ag)" },
          { label: "常规输入", val: t.ci, color: "var(--muted)" },
        ];
  const breakdownTotal = breakdownMode === "tok" ? tokSum : costSum;

  const topModels = [...(S.models[range] || [])]
    .filter((m) => activePids.includes(m.platform))
    .sort((a, b) =>
      breakdownMode === "tok"
        ? b.in + b.cr + b.cw + b.out - (a.in + a.cr + a.cw + a.out)
        : b.cost - a.cost
    )
    .slice(0, 8);
  const topModelColorMap = assignModelColors(
    topModels.map((m) => ({
      key: `${m.platform}-${m.model}`,
      label: m.model,
      modelName: m.model,
      platform: m.platform,
    })),
    "antigravity"
  ).colorMap;
  const maxModelVal = Math.max(
    1e-9,
    ...topModels.map((m) => (breakdownMode === "tok" ? m.in + m.cr + m.cw + m.out : m.cost))
  );

  const chartTitle = chartMode === "weekly" ? "按周趋势" : "每日趋势";

  const chartSeries = STACK_ORDER.map((p) => ({
    key: p,
    label: PLATFORM_META[p].name,
    color: PLATFORM_META[p].cssVar,
  }));

  return (
    <div className="sheet">
      <div className="filter-bar">
        <SegmentedControl<RangeKey>
          ariaLabel="时间范围"
          value={range}
          onChange={onRangeChange}
          options={[
            { value: "all", label: `全部 (${S.days}天)` },
            { value: "d90", label: "90 天" },
            { value: "d30", label: "30 天" },
            { value: "week", label: "7 天" },
            { value: "cur_week", label: "本周期" },
            { value: "today", label: "今日" },
          ]}
        />
        <SegmentedControl<PlatformFilter>
          ariaLabel="平台筛选"
          value={platform}
          onChange={onPlatformChange}
          options={[
            { value: "all", label: "全部" },
            { value: "antigravity", label: "AG", accentColor: "var(--ag)" },
            { value: "codex", label: "Codex", accentColor: "var(--cx)" },
            { value: "claude", label: "Claude", accentColor: "var(--cl)" },
            { value: "zcode", label: "Zcode", accentColor: "var(--zc)" },
            { value: "dsh", label: "DSH", accentColor: "var(--dsh)" },
          ]}
        />
      </div>

      {/* 头版：无框主数字 + 指标列 + 五平台比例直尺 + 五栏细线拆解 */}
      <section className="band band-tight">
        <div className="hero-ledger">
          <div>
            <div className="kicker">总 Token 消耗 · {rangeTitle[range]}</div>
            <div className="figure-xl">
              <AnimatedNumber value={totalTok} formatter={(v) => fmtTok(v)} />
            </div>
            <div className="sub-facts num">
              <span>活跃 <strong>{agg.activeDays}</strong> / {filteredDaily.length} 天</span>
              <span>日均 <strong>{fmtTok(dayAvgTok)}</strong></span>
              <span>均次 <strong>{t.n ? fmtTok(totalTok / t.n) : "0"}</strong></span>
              <span>本周期 <strong>{fmtTok(curWeekTok)}</strong></span>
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

        {/* 五平台比例直尺（按 Token 占比） */}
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

        {/* 五平台无框细线分栏 */}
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
                >
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", width: "100%", gap: 4 }}>
                    <span
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        fontSize: 12,
                        fontWeight: 500,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      <span className="swatch-bar" style={{ background: pm.cssVar }} />
                      {pm.navName}
                    </span>
                    <span className="num" style={{ fontSize: 10.5, color: "var(--muted)", flexShrink: 0 }}>
                      {share >= 0.1 ? `${share.toFixed(1)}%` : share > 0 ? "<0.1%" : "0%"}
                    </span>
                  </div>
                  <div style={{ display: "flex", alignItems: "flex-end", justifyContent: "space-between", width: "100%", gap: 6, marginTop: 2 }}>
                    <span className="num" style={{ fontFamily: "var(--display)", fontSize: 18, fontWeight: 600, letterSpacing: "-0.022em" }}>
                      {fmtTok(tok)}
                    </span>
                    <Sparkline values={sparklines[pid]} color={pm.cssVar} width={52} height={18} />
                  </div>
                  <div className="num" style={{ display: "flex", justifyContent: "space-between", width: "100%", fontSize: 10.5, color: "var(--muted)", marginTop: 2 }}>
                    <span>{fmtInt(b.n)} 次 · {fmtInt(sessCnt)}</span>
                    <span>{fmtUSD(b.cost)}</span>
                  </div>
                </button>
              </div>
            );
          })}
        </div>
      </section>

      {/* 主趋势图（历史按日/按周，近 24h 归属实时动态页） */}
      <section className="band band-tight">
        <div className="band-head">
          <h2 className="band-title">{chartTitle}</h2>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <SegmentedControl<ChartMode>
              value={chartMode}
              onChange={setChartMode}
              options={[
                { value: "daily", label: "按日" },
                { value: "weekly", label: "按周" },
              ]}
            />
            <select
              className="select-clean"
              value={metric}
              onChange={(e) => setMetric(e.target.value as TrendMetric)}
            >
              <option value="tok">Token</option>
              <option value="cost">费用 ($)</option>
              <option value="n">调用次数</option>
            </select>
          </div>
        </div>

        <StackedBarChart
          bins={trendBins}
          series={chartSeries}
          formatAxis={formatAxis}
          formatValue={formatVal}
          height={224}
          showLegend
        />
      </section>

      {/* Token / 费用构成 + 主力模型 */}
      <section className="band">
        <div className="split-2">
          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">{breakdownMode === "tok" ? "Token 构成" : "费用构成"}</h2>
              <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                <span className="band-meta num">
                  {breakdownMode === "tok" ? fmtTok(totalTok) : fmtUSD(t.cost)}
                </span>
                <SegmentedControl<BreakdownMode>
                  value={breakdownMode}
                  onChange={setBreakdownMode}
                  options={[
                    { value: "tok", label: "Token" },
                    { value: "cost", label: "费用" },
                  ]}
                />
              </div>
            </div>
            <div className="stack-bar" style={{ marginBottom: 16 }}>
              {breakdownParts
                .filter((p) => p.val > 0)
                .map((p) => (
                  <div
                    key={p.label}
                    className="stack-seg"
                    style={{ width: `${(p.val / breakdownTotal) * 100}%`, background: p.color }}
                  />
                ))}
            </div>
            <div className="kv-list">
              {breakdownParts.map((p) => (
                <div className="kv-row" key={p.label} style={{ padding: "8px 0", fontSize: 12.5 }}>
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 8, color: "var(--ink-2)" }}>
                    <span className="swatch-bar" style={{ background: p.color, height: 10 }} />
                    {p.label}
                  </span>
                  <span className="num">
                    <strong style={{ fontWeight: 600 }}>
                      {breakdownMode === "tok" ? fmtTok(p.val) : fmtUSD(p.val)}
                    </strong>
                    <span style={{ color: "var(--muted)", marginLeft: 10, display: "inline-block", width: 44, textAlign: "right" }}>
                      {((p.val / breakdownTotal) * 100).toFixed(1)}%
                    </span>
                  </span>
                </div>
              ))}
            </div>
          </div>

          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">主力模型</h2>
              <button type="button" className="link-btn" onClick={() => onNavigate("models")}>
                全部账单 <ArrowRight size={12} />
              </button>
            </div>
            <div className="rank-list">
              {topModels.length === 0 ? (
                <span style={{ color: "var(--muted)", fontSize: 12.5 }}>暂无记录</span>
              ) : (
                topModels.map((m) => {
                  const pm = PLATFORM_META[m.platform];
                  const mColor = topModelColorMap.get(`${m.platform}-${m.model}`) || pm.cssVar;
                  const mTok = m.in + m.cr + m.cw + m.out;
                  const val = breakdownMode === "tok" ? mTok : m.cost;
                  const pct = breakdownTotal > 0 ? (val / breakdownTotal) * 100 : 0;
                  return (
                    <div className="rank-item" key={`${m.platform}-${m.model}`}>
                      <div className="rank-top">
                        <span className="rank-name">
                          <span className="swatch-bar" style={{ background: mColor, height: 10 }} />
                          {m.model}
                        </span>
                        <span className="num">
                          <strong style={{ fontWeight: 600 }}>
                            {breakdownMode === "tok" ? fmtTok(mTok) : fmtUSD(m.cost)}
                          </strong>
                          <span style={{ color: "var(--muted)", marginLeft: 8, display: "inline-block", width: 44, textAlign: "right" }}>
                            {pct.toFixed(1)}%
                          </span>
                        </span>
                      </div>
                      <div className="hair-track">
                        <div
                          className="hair-fill"
                          style={{ width: `${(val / maxModelVal) * 100}%`, background: mColor }}
                        />
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          </div>
        </div>
      </section>

      <footer className="band-meta num" style={{ paddingTop: 14, lineHeight: 1.7 }}>
        单价核对 {data.pricing.checked_on} · Codex 含 {S.meta.cx_zst_files} 个 .zst 归档及 {fmtInt(S.meta.cx_auto_review)} 次自动审查（计 Token / $0）· DeepSeek Harness 含 {S.meta.dsh_zst_files} 个 .zstd 归档（按 UTC 高峰/非高峰半价折算）· Antigravity 排除 {S.meta.ag_skipped_zero} 条空占位
      </footer>
    </div>
  );
}
