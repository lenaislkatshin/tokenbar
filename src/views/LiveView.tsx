import { CSSProperties, useEffect, useMemo, useState } from "react";
import { ArrowRight } from "lucide-react";
import { DashboardSnapshot, PlatformFilter, PlatformId } from "../types";
import {
  fmtInt,
  fmtLatency,
  fmtPct,
  fmtRelative,
  fmtTok,
  fmtTokAxis,
  fmtTps,
  fmtUSD,
  fmtUSDAxis,
  PLATFORM_META,
  resolveEnabledPlatforms,
  shortProject,
} from "../utils/format";
import { AnimatedNumber } from "../components/AnimatedNumber";
import { buildPlatformFilterOptions, PlatformLogo } from "../components/PlatformLogo";
import { TipCard, TipRowItem, useTip } from "../components/Tooltip";
import { SegmentedControl } from "../components/SegmentedControl";
import { ChartBin, StackedBarChart } from "../components/StackedBarChart";

type Metric = "tok" | "cost" | "n";

interface LiveViewProps {
  data: DashboardSnapshot;
  onNavigate: (view: string) => void;
}

export function LiveView({ data, onNavigate }: LiveViewProps) {
  const [metric, setMetric] = useState<Metric>("tok");
  const [platFilter, setPlatFilter] = useState<PlatformFilter>("all");
  const [hoveredPlat, setHoveredPlat] = useState<PlatformId | null>(null);
  const tip = useTip();
  const [showAllSessions, setShowAllSessions] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const live = data.live;

  const enabledPlatforms = useMemo(
    () => resolveEnabledPlatforms(data.preferences.enabled_platforms),
    [data.preferences.enabled_platforms]
  );
  const enabledSet = useMemo(() => new Set(enabledPlatforms), [enabledPlatforms]);
  const effectivePlatFilter: PlatformFilter =
    platFilter === "all" || enabledSet.has(platFilter) ? platFilter : "all";
  const activeHoveredPlat = hoveredPlat && enabledSet.has(hoveredPlat) ? hoveredPlat : null;
  const chartSeries = useMemo(
    () =>
      enabledPlatforms.map((p) => ({
        key: p,
        label: PLATFORM_META[p].short,
        color: PLATFORM_META[p].cssVar,
        glyph: p,
      })),
    [enabledPlatforms]
  );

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
      for (const p of enabledPlatforms) {
        const v = effectivePlatFilter !== "all" && effectivePlatFilter !== p ? 0 : bucket[p];
        values[p] = v;
        total += v;
      }
      return { label: s.label, fullLabel: s.full_label, values, total };
    });
  }, [live.rolling_24h, metric, effectivePlatFilter, enabledPlatforms]);

  const enabledEvents = useMemo(
    () => live.recent_events.filter((e) => enabledSet.has(e.platform)),
    [live.recent_events, enabledSet]
  );

  const filteredEvents = useMemo(
    () =>
      effectivePlatFilter === "all"
        ? enabledEvents
        : enabledEvents.filter((e) => e.platform === effectivePlatFilter),
    [enabledEvents, effectivePlatFilter]
  );

  const filteredSessions = useMemo(
    () =>
      live.active_sessions.filter(
        (s) =>
          enabledSet.has(s.platform) &&
          (effectivePlatFilter === "all" || s.platform === effectivePlatFilter)
      ),
    [live.active_sessions, enabledSet, effectivePlatFilter]
  );

  const activePids = useMemo<PlatformId[]>(
    () => (effectivePlatFilter === "all" ? enabledPlatforms : [effectivePlatFilter]),
    [effectivePlatFilter, enabledPlatforms]
  );
  const enabledTodayTokens = useMemo(
    () => enabledPlatforms.reduce((sum, p) => sum + (live.today_tokens_by_platform[p] || 0), 0),
    [enabledPlatforms, live.today_tokens_by_platform]
  );
  const enabledTodayCost = useMemo(
    () => enabledPlatforms.reduce((sum, p) => sum + (live.today_by_platform[p] || 0), 0),
    [enabledPlatforms, live.today_by_platform]
  );
  const enabledTodayReqs = useMemo(
    () => enabledPlatforms.reduce((sum, p) => sum + (live.today_requests_by_platform[p] || 0), 0),
    [enabledPlatforms, live.today_requests_by_platform]
  );
  const heroTodayTokens =
    effectivePlatFilter === "all"
      ? enabledTodayTokens
      : live.today_tokens_by_platform[effectivePlatFilter];
  const heroTodayCost =
    effectivePlatFilter === "all" ? enabledTodayCost : live.today_by_platform[effectivePlatFilter];
  const heroTodayReqs =
    effectivePlatFilter === "all"
      ? enabledTodayReqs
      : live.today_requests_by_platform[effectivePlatFilter];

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
    () => enabledPlatforms.filter((p) => live.today_tokens_by_platform[p] > 0).length,
    [enabledPlatforms, live.today_tokens_by_platform]
  );
  const avgTokPerReq = heroTodayReqs > 0 ? heroTodayTokens / heroTodayReqs : 0;
  const allTodayTokSum = Math.max(1, enabledTodayTokens);
  const singlePlatShare =
    effectivePlatFilter !== "all" && enabledTodayTokens > 0
      ? (heroTodayTokens / enabledTodayTokens) * 100
      : 0;
  const shownSessions = showAllSessions ? filteredSessions : filteredSessions.slice(0, 12);
  const platformOptions = useMemo(
    () => buildPlatformFilterOptions(enabledPlatforms),
    [enabledPlatforms]
  );
  const lastEventTs = enabledEvents[0]?.ts_ms ?? null;
  const platColsStyle = { "--plat-cols": enabledPlatforms.length } as CSSProperties;

  return (
    <div className="sheet">
      <div className="filter-bar">
        {enabledPlatforms.length > 1 ? (
          <SegmentedControl<PlatformFilter>
            ariaLabel="平台筛选"
            variant="tabs"
            value={effectivePlatFilter}
            onChange={(next) => {
              setPlatFilter(next);
              setHoveredPlat(null);
            }}
            options={platformOptions}
          />
        ) : (
          <span
            className="inline-row text-ink2"
            style={{ fontSize: 13, fontWeight: 500, padding: "11px 0" }}
          >
            <PlatformLogo platform={enabledPlatforms[0]} size={13} />
            {PLATFORM_META[enabledPlatforms[0]].navName}
          </span>
        )}
        <span className="band-meta num">最近活动 {fmtRelative(lastEventTs, nowMs)}</span>
      </div>

      <section className="band band-tight">
        <div className="hero-ledger" data-cols={enabledPlatforms.length}>
          <div
            className="hero-lead"
            {...tip.bind(
              <TipCard
                rows={[
                  { label: "均次 Token", value: fmtTok(avgTokPerReq) },
                  { label: "输出 Token", value: fmtTok(todayStats.out) },
                  ...(effectivePlatFilter === "all"
                    ? [
                        {
                          label: "今日活跃平台",
                          value: `${activePlatCount} / ${enabledPlatforms.length}`,
                        },
                      ]
                    : []),
                ]}
              />
            )}
          >
            <div className="kicker">
              {effectivePlatFilter === "all"
                ? "今日 Token 消耗"
                : `${PLATFORM_META[effectivePlatFilter].navName} · 今日 Token 消耗`}
            </div>
            <div className="figure-xl">
              <AnimatedNumber value={heroTodayTokens} formatter={(v) => fmtTok(v)} />
            </div>
          </div>

          <div className="kpi-columns">
            <div
              className="kpi-col"
              {...tip.bind(
                <TipCard
                  rows={[
                    {
                      label: "均次费用",
                      value: heroTodayReqs ? fmtUSD(heroTodayCost / heroTodayReqs, 3) : "$0.000",
                    },
                  ]}
                />
              )}
            >
              <span className="kpi-label">今日费用</span>
              <span className="kpi-val">
                <AnimatedNumber value={heroTodayCost} formatter={(v) => fmtUSD(v)} />
              </span>
            </div>
            <div
              className="kpi-col"
              {...tip.bind(
                <TipCard rows={[{ label: "活跃会话", value: fmtInt(filteredSessions.length) }]} />
              )}
            >
              <span className="kpi-label">今日请求</span>
              <span className="kpi-val">
                <AnimatedNumber value={heroTodayReqs} formatter={fmtInt} />
              </span>
            </div>
            <div
              className="kpi-col"
              {...tip.bind(
                <TipCard
                  rows={[
                    { label: "缓存读", value: fmtTok(todayStats.cr) },
                    { label: "输出", value: fmtTok(todayStats.out) },
                  ]}
                />
              )}
            >
              <span className="kpi-label">缓存命中</span>
              <span className="kpi-val num">{todayStats.cacheHit.toFixed(1)}%</span>
            </div>
          </div>
        </div>

        <div className="proportion-ruler" style={{ marginBottom: 0 }}>
          {effectivePlatFilter === "all"
            ? enabledPlatforms
                .filter((p) => live.today_tokens_by_platform[p] > 0)
                .map((p) => {
                  const tok = live.today_tokens_by_platform[p];
                  const share = (tok / allTodayTokSum) * 100;
                  const dimmed = activeHoveredPlat !== null && activeHoveredPlat !== p;
                  const rulerTip = (
                    <TipCard
                      title={PLATFORM_META[p].name}
                      accent={PLATFORM_META[p].cssVar}
                      badge={fmtPct(share)}
                      rows={[
                        { label: "今日 Token", value: fmtTok(tok) },
                        { label: "今日费用", value: fmtUSD(live.today_by_platform[p]) },
                      ]}
                    />
                  );
                  return (
                    <span
                      key={p}
                      className={`is-interactive ${dimmed ? "is-dimmed" : ""}`}
                      style={{
                        width: `${Math.max(0.5, share)}%`,
                        background: PLATFORM_META[p].cssVar,
                      }}
                      onMouseEnter={(e) => {
                        setHoveredPlat(p);
                        tip.show(e.currentTarget, rulerTip);
                      }}
                      onMouseLeave={() => {
                        setHoveredPlat(null);
                        tip.hide();
                      }}
                      onClick={() => onNavigate(p)}
                    />
                  );
                })
            : heroTodayTokens > 0 && (
                <span
                  style={{
                    width: `${Math.max(0.5, singlePlatShare)}%`,
                    background: PLATFORM_META[effectivePlatFilter].cssVar,
                  }}
                  {...tip.bind(
                    <TipCard
                      title={PLATFORM_META[effectivePlatFilter].name}
                      accent={PLATFORM_META[effectivePlatFilter].cssVar}
                      badge={fmtPct(singlePlatShare)}
                      rows={[{ label: "今日占全平台", value: fmtPct(singlePlatShare) }]}
                    />
                  )}
                />
              )}
        </div>

        {effectivePlatFilter === "all" ? (
          <div
            className="live-plat-strip"
            data-cols={enabledPlatforms.length}
            style={platColsStyle}
          >
            {enabledPlatforms.map((p) => {
              const pm = PLATFORM_META[p];
              const tok = live.today_tokens_by_platform[p];
              const cost = live.today_by_platform[p];
              const reqs = live.today_requests_by_platform[p];
              const share = enabledTodayTokens > 0 ? (tok / enabledTodayTokens) * 100 : 0;
              const isIdle = tok <= 0;
              const isActive = activeHoveredPlat === p;
              const platTip = isIdle ? (
                <TipCard title={pm.name} accent={pm.cssVar} note="今日暂无消耗，点击查看历史详情" />
              ) : (
                <TipCard
                  title={pm.name}
                  accent={pm.cssVar}
                  badge={fmtPct(share)}
                  rows={[
                    { label: "今日 Token", value: fmtTok(tok) },
                    { label: "今日费用", value: fmtUSD(cost) },
                    { label: "今日请求", value: `${fmtInt(reqs)} 次` },
                  ]}
                />
              );
              return (
                <div className="live-plat-cell" key={p}>
                  <button
                    type="button"
                    className={`live-plat-btn ${isIdle ? "is-idle" : ""} ${isActive ? "is-active" : ""}`}
                    onClick={() => onNavigate(p)}
                    onMouseEnter={(e) => {
                      if (!isIdle) setHoveredPlat(p);
                      tip.show(e.currentTarget, platTip);
                    }}
                    onMouseLeave={() => {
                      setHoveredPlat(null);
                      tip.hide();
                    }}
                  >
                    <div className="live-plat-top">
                      <span className="live-plat-name">
                        <PlatformLogo platform={p} size={13} />
                        <span className="truncate">{pm.short}</span>
                      </span>
                      {!isIdle && <span className="live-plat-share num">{fmtPct(share)}</span>}
                    </div>
                    <div className="live-plat-bottom num">
                      <span className="live-plat-tok">{fmtTok(tok)}</span>
                    </div>
                  </button>
                </div>
              );
            })}
          </div>
        ) : (
          <div className="live-plat-focus num">
            <span className="inline-row">
              <PlatformLogo platform={effectivePlatFilter} size={12} />
              <span>
                {heroTodayTokens > 0 ? (
                  <>
                    今日占全平台 <strong>{fmtPct(singlePlatShare)}</strong>
                  </>
                ) : (
                  `${PLATFORM_META[effectivePlatFilter].navName} 今日暂无消耗`
                )}
              </span>
            </span>
            <button
              type="button"
              className="link-btn"
              onClick={() => onNavigate(effectivePlatFilter)}
            >
              查看 {PLATFORM_META[effectivePlatFilter].navName} 详情 <ArrowRight size={12} />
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
          series={chartSeries}
          formatAxis={(v) =>
            metric === "cost" ? fmtUSDAxis(v) : metric === "tok" ? fmtTokAxis(v) : fmtInt(v)
          }
          formatValue={(v) =>
            metric === "cost" ? fmtUSD(v) : metric === "tok" ? fmtTok(v) : fmtInt(v)
          }
          axisMode={metric === "n" ? "integer" : "number"}
          height={200}
          maxLegendItems={enabledPlatforms.length}
          trimEmptyEdges={false}
          seriesNoun="平台"
          showLegend
          emptyText="过去 24 小时暂无调用"
        />
      </section>

      <section className="band">
        <div className="band-head">
          <h2 className="band-title">今日活跃会话</h2>
          {filteredSessions.length > 12 ? (
            <button
              type="button"
              className="link-btn"
              onClick={() => setShowAllSessions((v) => !v)}
            >
              {showAllSessions ? "收起至前 12 个" : `展开全部 ${filteredSessions.length} 个`}
            </button>
          ) : (
            <span className="band-meta num">{filteredSessions.length}</span>
          )}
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
                      <td className="text-ink2">
                        <span className="inline-row">
                          <PlatformLogo platform={s.platform} size={13} />
                          {pm.navName}
                        </span>
                      </td>
                      <td className="cell-proj" {...tip.bind(s.project)}>
                        {shortProject(s.project)}
                      </td>
                      <td
                        className="cell-ellipsis"
                        {...tip.bind(s.title, { onlyWhenTruncated: true })}
                      >
                        {s.title || s.session_id.slice(0, 12)}
                      </td>
                      <td className="text-left text-ink2">{s.model}</td>
                      <td className="num text-ink2">{fmtInt(s.calls)}</td>
                      <td className="num">
                        <strong>{fmtTok(s.tokens)}</strong>
                      </td>
                      <td className="num">{fmtUSD(s.cost)}</td>
                      <td className="num text-data-muted">{fmtRelative(s.last_ts_ms, nowMs)}</td>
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
          <span className="band-meta num">{filteredEvents.length}</span>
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
                {...tip.bind("端到端输出速度（输出 Token ÷ 请求耗时，不含工具执行）")}
              >
                速度
              </span>
              <span className="text-right">费用</span>
            </div>
            {filteredEvents.map((ev, i) => {
              const pm = PLATFORM_META[ev.platform];
              const totalTok = ev.input + ev.cache_read + ev.cache_write + ev.output;
              const isFresh = nowMs - ev.ts_ms < 90_000;
              const speedRows: TipRowItem[] = [];
              if (ev.requests > 1)
                speedRows.push({ label: "本轮请求", value: `${fmtInt(ev.requests)} 次` });
              if (ev.output > 0)
                speedRows.push({ label: "输出", value: `${fmtInt(ev.output)} tok` });
              if (ev.e2e_ms != null)
                speedRows.push({
                  label: ev.requests > 1 ? "请求耗时合计" : "请求耗时",
                  value: fmtLatency(ev.e2e_ms),
                });
              if (ev.tps != null) speedRows.push({ label: "端到端速度", value: fmtTps(ev.tps) });
              if (ev.decode_tps != null)
                speedRows.push({ label: "纯解码速度", value: fmtTps(ev.decode_tps) });
              if (ev.ttft_ms != null)
                speedRows.push({
                  label: ev.requests > 1 ? "平均 TTFT" : "TTFT",
                  value: fmtLatency(ev.ttft_ms),
                });
              const modelTip =
                ev.effort && ev.effort !== "未记录" ? (
                  <TipCard
                    title={ev.model}
                    accent={pm.cssVar}
                    rows={[{ label: "思考 / 推理强度", value: ev.effort }]}
                  />
                ) : (
                  ev.model
                );
              const projTitleTip = (
                <TipCard
                  title={ev.project}
                  accent={pm.cssVar}
                  note={ev.session_title || undefined}
                />
              );
              return (
                <div key={`${ev.ts_ms}-${ev.platform}-${i}`} className="event-row">
                  <span
                    className="mono"
                    style={{ fontSize: 12, color: isFresh ? "var(--live)" : "var(--muted-data)" }}
                  >
                    {ev.time_label}
                  </span>
                  <span className="inline-row text-ink2" style={{ fontSize: 12, minWidth: 0 }}>
                    <PlatformLogo platform={ev.platform} size={12} />
                    <span className="truncate">{pm.short}</span>
                  </span>
                  <span
                    className="truncate text-ink2"
                    {...tip.bind(modelTip, {
                      onlyWhenTruncated: !(ev.effort && ev.effort !== "未记录"),
                    })}
                  >
                    {ev.model}
                  </span>
                  <span className="truncate" {...tip.bind(projTitleTip)}>
                    <span className="text-data-muted">{shortProject(ev.project)}</span>
                    {ev.session_title ? ` · ${ev.session_title}` : ""}
                  </span>
                  <span className="num text-right" style={{ fontWeight: 600 }}>
                    {fmtTok(totalTok)}
                  </span>
                  <span
                    className={`num text-right ${ev.tps != null ? "text-ink2" : "text-muted"}`}
                    {...tip.bind(speedRows.length > 0 ? <TipCard rows={speedRows} /> : undefined)}
                  >
                    {fmtTps(ev.tps, "short")}
                  </span>
                  <span className="num text-right">{fmtUSD(ev.cost, ev.cost < 0.01 ? 4 : 2)}</span>
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}
