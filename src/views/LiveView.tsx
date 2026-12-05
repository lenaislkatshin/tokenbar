import { useEffect, useMemo, useState } from "react";
import { ArrowRight } from "lucide-react";
import { DashboardSnapshot, PlatformFilter, PlatformId } from "../types";
import {
  ALL_PLATFORMS,
  fmtInt,
  fmtLatency,
  fmtPct,
  fmtRelative,
  fmtTok,
  fmtTps,
  fmtUSD,
  fmtUSDCompact,
  PLATFORM_META,
  shortProject,
  STACK_ORDER,
} from "../utils/format";
import { AnimatedNumber } from "../components/AnimatedNumber";
import { buildPlatformFilterOptions, PlatformLogo } from "../components/PlatformLogo";
import { SegmentedControl } from "../components/SegmentedControl";
import { ChartBin, StackedBarChart } from "../components/StackedBarChart";

type Metric = "tok" | "cost" | "n";

const CHART_SERIES = STACK_ORDER.map((p) => ({
  key: p,
  label: PLATFORM_META[p].name,
  color: PLATFORM_META[p].cssVar,
  glyph: p,
}));

interface LiveViewProps {
  data: DashboardSnapshot;
  onNavigate: (view: string) => void;
}

export function LiveView({ data, onNavigate }: LiveViewProps) {
  const [metric, setMetric] = useState<Metric>("tok");
  const [platFilter, setPlatFilter] = useState<PlatformFilter>("all");
  const [hoveredPlat, setHoveredPlat] = useState<PlatformId | null>(null);
  const [showAllSessions, setShowAllSessions] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const live = data.live;

  // 仅实时动态页需要 5 秒心跳刷新相对时间，避免驱动其余视图无谓重渲染
  useEffect(() => {
    const id = window.setInterval(() => setNowMs(Date.now()), 5000);
    return () => window.clearInterval(id);
  }, []);

  const rollingBins: ChartBin[] = useMemo(() => {
    return live.rolling_24h.map((s) => {
      const bucket = s[metric];
      const values: Record<string, number> = {};
      let total = 0;
      for (const p of STACK_ORDER) {
        const v = platFilter !== "all" && platFilter !== p ? 0 : bucket[p];
        values[p] = v;
        total += v;
      }
      return { label: s.label, fullLabel: s.full_label, values, total };
    });
  }, [live.rolling_24h, metric, platFilter]);

  const filteredEvents = useMemo(
    () =>
      platFilter === "all"
        ? live.recent_events
        : live.recent_events.filter((e) => e.platform === platFilter),
    [live.recent_events, platFilter]
  );

  const filteredSessions = useMemo(
    () =>
      platFilter === "all"
        ? live.active_sessions
        : live.active_sessions.filter((s) => s.platform === platFilter),
    [live.active_sessions, platFilter]
  );

  const activePids = useMemo<PlatformId[]>(
    () => (platFilter === "all" ? ALL_PLATFORMS : [platFilter]),
    [platFilter]
  );
  const heroTodayTokens =
    platFilter === "all" ? live.today_tokens : live.today_tokens_by_platform[platFilter];
  const heroTodayCost = platFilter === "all" ? live.today_cost : live.today_by_platform[platFilter];
  const heroTodayReqs =
    platFilter === "all" ? live.today_requests : live.today_requests_by_platform[platFilter];

  const todayStats = useMemo(() => {
    const row = data.summary.daily.find((r) => r.d === live.today_date);
    let inp = 0;
    let cr = 0;
    let cw = 0;
    let out = 0;
    if (row) {
      for (const p of activePids) {
        inp += row[p].in;
        cr += row[p].cr;
        cw += row[p].cw;
        out += row[p].out;
      }
    }
    const rawIn = inp + cr + cw;
    return {
      cacheHit: rawIn > 0 ? (cr / rawIn) * 100 : 0,
      cr,
      out,
    };
  }, [data.summary.daily, live.today_date, activePids]);

  const activePlatCount = useMemo(
    () => ALL_PLATFORMS.filter((p) => live.today_tokens_by_platform[p] > 0).length,
    [live.today_tokens_by_platform]
  );
  const avgTokPerReq = heroTodayReqs > 0 ? heroTodayTokens / heroTodayReqs : 0;
  const allTodayTokSum = Math.max(1, live.today_tokens);
  const singlePlatShare =
    platFilter !== "all" && live.today_tokens > 0 ? (heroTodayTokens / live.today_tokens) * 100 : 0;
  const shownSessions = showAllSessions ? filteredSessions : filteredSessions.slice(0, 12);
  const platformOptions = useMemo(() => buildPlatformFilterOptions(), []);

  return (
    <div className="sheet">
      <div className="filter-bar">
        <SegmentedControl<PlatformFilter>
          ariaLabel="平台筛选"
          variant="tabs"
          value={platFilter}
          onChange={(next) => {
            setPlatFilter(next);
            setHoveredPlat(null);
          }}
          options={platformOptions}
        />
        <span className="band-meta num">最近活动 {fmtRelative(live.last_event_ts_ms, nowMs)}</span>
      </div>

      <section className="band band-tight">
        <div className="hero-ledger">
          <div className="hero-lead">
            <div className="kicker">
              {platFilter === "all"
                ? "今日 Token 消耗"
                : `${PLATFORM_META[platFilter].navName} · 今日 Token 消耗`}
            </div>
            <div className="figure-xl">
              <AnimatedNumber value={heroTodayTokens} formatter={(v) => fmtTok(v)} />
            </div>
            <div className="sub-facts num">
              <span>
                均次 <strong>{fmtTok(avgTokPerReq)}</strong>
              </span>
              <span>
                输出 <strong>{fmtTok(todayStats.out)}</strong>
              </span>
              {platFilter === "all" && (
                <span>
                  活跃 <strong>{activePlatCount}</strong> / {ALL_PLATFORMS.length} 平台
                </span>
              )}
            </div>
          </div>

          <div className="kpi-columns">
            <div className="kpi-col">
              <span className="kpi-label">今日费用</span>
              <span className="kpi-val">
                <AnimatedNumber value={heroTodayCost} formatter={(v) => fmtUSD(v)} />
              </span>
              <span className="kpi-sub num">
                均次 {heroTodayReqs ? fmtUSD(heroTodayCost / heroTodayReqs, 3) : "$0.000"}
              </span>
            </div>
            <div className="kpi-col">
              <span className="kpi-label">今日请求</span>
              <span className="kpi-val">
                <AnimatedNumber value={heroTodayReqs} formatter={fmtInt} />
              </span>
              <span className="kpi-sub num">{filteredSessions.length} 活跃会话</span>
            </div>
            <div className="kpi-col">
              <span className="kpi-label">缓存命中</span>
              <span className="kpi-val num">{todayStats.cacheHit.toFixed(1)}%</span>
              <span className="kpi-sub num">缓存读 {fmtTok(todayStats.cr)}</span>
            </div>
          </div>
        </div>

        <div className="proportion-ruler" style={{ marginBottom: 0 }}>
          {platFilter === "all"
            ? ALL_PLATFORMS.filter((p) => live.today_tokens_by_platform[p] > 0).map((p) => {
                const tok = live.today_tokens_by_platform[p];
                const share = (tok / allTodayTokSum) * 100;
                const dimmed = hoveredPlat !== null && hoveredPlat !== p;
                return (
                  <span
                    key={p}
                    className={`is-interactive ${dimmed ? "is-dimmed" : ""}`}
                    style={{
                      width: `${Math.max(0.5, share)}%`,
                      background: PLATFORM_META[p].cssVar,
                    }}
                    title={`${PLATFORM_META[p].name} · ${fmtTok(tok)} (${fmtPct(share)})`}
                    onMouseEnter={() => setHoveredPlat(p)}
                    onMouseLeave={() => setHoveredPlat(null)}
                    onClick={() => onNavigate(p)}
                  />
                );
              })
            : heroTodayTokens > 0 && (
                <span
                  style={{
                    width: `${Math.max(0.5, singlePlatShare)}%`,
                    background: PLATFORM_META[platFilter].cssVar,
                  }}
                  title={`${PLATFORM_META[platFilter].name} 占今日全平台 ${fmtPct(singlePlatShare)}`}
                />
              )}
        </div>

        {platFilter === "all" ? (
          <div className="live-plat-strip">
            {ALL_PLATFORMS.map((p) => {
              const pm = PLATFORM_META[p];
              const tok = live.today_tokens_by_platform[p];
              const cost = live.today_by_platform[p];
              const reqs = live.today_requests_by_platform[p];
              const share = live.today_tokens > 0 ? (tok / live.today_tokens) * 100 : 0;
              const isIdle = tok <= 0;
              const isActive = hoveredPlat === p;
              return (
                <div className="live-plat-cell" key={p}>
                  <button
                    type="button"
                    className={`live-plat-btn ${isIdle ? "is-idle" : ""} ${isActive ? "is-active" : ""}`}
                    onClick={() => onNavigate(p)}
                    onMouseEnter={() => {
                      if (!isIdle) setHoveredPlat(p);
                    }}
                    onMouseLeave={() => setHoveredPlat(null)}
                    title={
                      isIdle
                        ? `${pm.name} 今日暂无消耗（点击查看详情）`
                        : `${pm.name} · ${fmtTok(tok)} (${fmtPct(share)}) · ${fmtInt(reqs)} 次请求 · ${fmtUSD(cost)}（点击查看详情）`
                    }
                  >
                    <div className="live-plat-top">
                      <span className="live-plat-name">
                        <PlatformLogo platform={p} size={12} />
                        <span className="truncate">{pm.navName}</span>
                      </span>
                      {!isIdle && <span className="live-plat-share num">{fmtPct(share)}</span>}
                    </div>
                    <div className="live-plat-bottom num">
                      <span className="live-plat-tok">{fmtTok(tok)}</span>
                      {!isIdle && <span className="live-plat-cost">{fmtUSD(cost)}</span>}
                    </div>
                  </button>
                </div>
              );
            })}
          </div>
        ) : (
          <div className="live-plat-focus num">
            <span className="inline-row">
              <PlatformLogo platform={platFilter} size={12} />
              <span>
                {heroTodayTokens > 0 ? (
                  <>
                    今日占全平台 <strong>{fmtPct(singlePlatShare)}</strong>（
                    {fmtTok(heroTodayTokens)} / {fmtTok(live.today_tokens)}）
                  </>
                ) : (
                  `${PLATFORM_META[platFilter].navName} 今日暂无消耗`
                )}
              </span>
            </span>
            <button type="button" className="link-btn" onClick={() => onNavigate(platFilter)}>
              查看 {PLATFORM_META[platFilter].navName} 详情 <ArrowRight size={12} />
            </button>
          </div>
        )}
      </section>

      <section className="band band-tight">
        <div className="band-head">
          <h2 className="band-title">过去 24 小时</h2>
          <SegmentedControl<Metric>
            value={metric}
            onChange={setMetric}
            options={[
              { value: "tok", label: "Token" },
              { value: "cost", label: "费用" },
              { value: "n", label: "请求" },
            ]}
          />
        </div>
        <StackedBarChart
          bins={rollingBins}
          series={CHART_SERIES}
          formatAxis={(v) =>
            metric === "cost" ? fmtUSDCompact(v) : metric === "tok" ? fmtTok(v) : fmtInt(v)
          }
          formatValue={(v) =>
            metric === "cost" ? fmtUSD(v) : metric === "tok" ? fmtTok(v) : fmtInt(v)
          }
          height={200}
          trimEmptyEdges={false}
          seriesNoun="平台"
          showLegend
          emptyText="过去 24 小时暂无调用"
        />
      </section>

      <section className="band">
        <div className="band-head">
          <h2 className="band-title">今日活跃会话</h2>
          <div className="inline-row" style={{ gap: 10 }}>
            <span className="band-meta num">{filteredSessions.length} 个</span>
            {filteredSessions.length > 12 && (
              <button
                type="button"
                className="link-btn"
                onClick={() => setShowAllSessions((v) => !v)}
              >
                {showAllSessions ? "收起至前 12 个" : `展开全部 ${filteredSessions.length} 个`}
              </button>
            )}
          </div>
        </div>
        {filteredSessions.length === 0 ? (
          <div className="empty-note">今日暂无活跃会话</div>
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>平台</th>
                  <th className="text-left">项目</th>
                  <th className="text-left">会话</th>
                  <th className="text-left">最近模型</th>
                  <th>请求</th>
                  <th>Token</th>
                  <th>费用</th>
                  <th>最近活动</th>
                </tr>
              </thead>
              <tbody>
                {shownSessions.map((s) => {
                  const pm = PLATFORM_META[s.platform];
                  return (
                    <tr key={`${s.platform}-${s.session_id}`}>
                      <td>
                        <span className="inline-row">
                          <PlatformLogo platform={s.platform} size={13} />
                          {pm.navName}
                        </span>
                      </td>
                      <td className="cell-proj" title={s.project}>
                        {shortProject(s.project)}
                      </td>
                      <td className="cell-ellipsis" title={s.title}>
                        {s.title || s.session_id.slice(0, 12)}
                      </td>
                      <td className="text-left">{s.model}</td>
                      <td className="num">{fmtInt(s.calls)}</td>
                      <td className="num">
                        <strong>{fmtTok(s.tokens)}</strong>
                      </td>
                      <td className="num text-ink2">{fmtUSD(s.cost)}</td>
                      <td className="num text-muted">{fmtRelative(s.last_ts_ms, nowMs)}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="band">
        <div className="band-head">
          <h2 className="band-title">调用流水</h2>
          <span className="band-meta num">最近 {filteredEvents.length} 条</span>
        </div>
        {filteredEvents.length === 0 ? (
          <div className="empty-note">暂无调用流水</div>
        ) : (
          <div>
            <div className="event-row head-row">
              <span>时间</span>
              <span>平台</span>
              <span>模型</span>
              <span>项目 / 会话</span>
              <span className="text-right">Token</span>
              <span
                className="text-right"
                title="端到端输出速度（输出 Token ÷ 请求耗时，不含工具执行）"
              >
                速度
              </span>
              <span className="text-right">费用</span>
            </div>
            {filteredEvents.map((ev, i) => {
              const pm = PLATFORM_META[ev.platform];
              const totalTok = ev.input + ev.cache_read + ev.cache_write + ev.output;
              const isFresh = nowMs - ev.ts_ms < 90_000;
              const speedTipParts: string[] = [];
              if (ev.output > 0) speedTipParts.push(`输出 ${fmtInt(ev.output)} tok`);
              if (ev.e2e_ms != null) speedTipParts.push(`耗时 ${fmtLatency(ev.e2e_ms)}`);
              if (ev.tps != null) speedTipParts.push(`端到端 ${fmtTps(ev.tps)}`);
              if (ev.decode_tps != null) speedTipParts.push(`纯解码 ${fmtTps(ev.decode_tps)}`);
              if (ev.ttft_ms != null) speedTipParts.push(`TTFT ${fmtLatency(ev.ttft_ms)}`);
              return (
                <div key={`${ev.ts_ms}-${ev.platform}-${i}`} className="event-row">
                  <span
                    className="mono"
                    style={{ fontSize: 11.5, color: isFresh ? "var(--live)" : "var(--muted)" }}
                  >
                    {ev.time_label}
                  </span>
                  <span className="inline-row" style={{ fontSize: 12 }}>
                    <PlatformLogo platform={ev.platform} size={12} />
                    {pm.short}
                  </span>
                  <span
                    className="truncate"
                    title={
                      ev.effort && ev.effort !== "未记录" ? `${ev.model} · ${ev.effort}` : ev.model
                    }
                  >
                    {ev.model}
                  </span>
                  <span
                    className="truncate text-ink2"
                    title={`${ev.project} · ${ev.session_title}`}
                  >
                    <span className="text-muted">{shortProject(ev.project)}</span>
                    {ev.session_title ? ` · ${ev.session_title}` : ""}
                  </span>
                  <span className="num text-right" style={{ fontWeight: 600 }}>
                    {fmtTok(totalTok)}
                  </span>
                  <span
                    className={`num text-right ${ev.tps != null ? "text-ink2" : "text-muted"}`}
                    style={{ fontSize: 12 }}
                    title={speedTipParts.length > 0 ? speedTipParts.join(" · ") : undefined}
                  >
                    {fmtTps(ev.tps, "short")}
                  </span>
                  <span className="num text-right text-ink2">
                    {fmtUSD(ev.cost, ev.cost < 0.01 ? 4 : 2)}
                  </span>
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}
