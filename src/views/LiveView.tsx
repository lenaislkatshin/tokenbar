import { useMemo, useState } from "react";
import { DashboardSnapshot, PlatformId } from "../types";
import {
  ALL_PLATFORMS,
  fmtInt,
  fmtRelative,
  fmtTok,
  fmtUSD,
  fmtUSDCompact,
  PLATFORM_META,
  shortProject,
} from "../utils/format";
import { AnimatedNumber } from "../components/AnimatedNumber";
import { SegmentedControl } from "../components/SegmentedControl";
import { ChartBin, StackedBarChart } from "../components/StackedBarChart";

type Metric = "tok" | "cost" | "n";
type PlatformFilter = "all" | PlatformId;

const STACK_ORDER: PlatformId[] = ["claude", "codex", "antigravity", "zcode", "dsh"];

interface LiveViewProps {
  data: DashboardSnapshot;
  nowMs: number;
  onNavigate: (view: string) => void;
}

export function LiveView({ data, nowMs, onNavigate }: LiveViewProps) {
  const [metric, setMetric] = useState<Metric>("tok");
  const [platFilter, setPlatFilter] = useState<PlatformFilter>("all");
  const [showAllSessions, setShowAllSessions] = useState(false);
  const live = data.live;

  const rollingBins: ChartBin[] = useMemo(() => {
    return live.rolling_24h.map((s) => {
      const pick = (p: PlatformId) => {
        if (platFilter !== "all" && platFilter !== p) return 0;
        if (p === "antigravity") return metric === "cost" ? s.ag_cost : metric === "n" ? s.ag_n : s.ag_tok;
        if (p === "codex") return metric === "cost" ? s.cx_cost : metric === "n" ? s.cx_n : s.cx_tok;
        if (p === "claude") return metric === "cost" ? s.cl_cost : metric === "n" ? s.cl_n : s.cl_tok;
        if (p === "zcode") return metric === "cost" ? s.zc_cost : metric === "n" ? s.zc_n : s.zc_tok;
        return metric === "cost" ? s.dsh_cost : metric === "n" ? s.dsh_n : s.dsh_tok;
      };
      const values: Record<string, number> = {};
      let total = 0;
      for (const p of STACK_ORDER) {
        values[p] = pick(p);
        total += values[p];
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

  const activePids: PlatformId[] = platFilter === "all" ? ALL_PLATFORMS : [platFilter];
  const heroTodayTokens =
    platFilter === "all" ? live.today_tokens : live.today_tokens_by_platform[platFilter];
  const heroTodayCost =
    platFilter === "all" ? live.today_cost : live.today_by_platform[platFilter];
  const heroTodayReqs =
    platFilter === "all" ? live.today_requests : live.today_requests_by_platform[platFilter];
  const heroCurWeekTokens =
    platFilter === "all" ? live.cur_week_tokens : live.cur_week_tokens_by_platform[platFilter];
  const heroCurWeekCost =
    platFilter === "all" ? live.cur_week_cost : live.cur_week_by_platform[platFilter];
  const todayTokSum = Math.max(1, heroTodayTokens);
  const shownSessions = showAllSessions ? filteredSessions : filteredSessions.slice(0, 12);

  return (
    <div className="sheet">
      <div className="filter-bar">
        <SegmentedControl<PlatformFilter>
          value={platFilter}
          onChange={setPlatFilter}
          options={[
            { value: "all", label: "全部" },
            { value: "antigravity", label: "AG", accentColor: "var(--ag)" },
            { value: "codex", label: "Codex", accentColor: "var(--cx)" },
            { value: "claude", label: "Claude", accentColor: "var(--cl)" },
            { value: "zcode", label: "Zcode", accentColor: "var(--zc)" },
            { value: "dsh", label: "DSH", accentColor: "var(--dsh)" },
          ]}
        />
        <span className="band-meta num">最近活动 {fmtRelative(live.last_event_ts_ms, nowMs)}</span>
      </div>

      <section className="band band-tight">
        <div className="hero-ledger">
          <div>
            <div className="kicker">
              今日 Token 消耗 · {live.today_date}
              {platFilter !== "all" ? ` · ${PLATFORM_META[platFilter].name}` : ""}
            </div>
            <div className="figure-xl">
              <AnimatedNumber value={heroTodayTokens} formatter={(v) => fmtTok(v)} />
            </div>
            <div className="sub-facts num">
              {activePids.map((p) => (
                <span
                  key={p}
                  style={{ display: "inline-flex", alignItems: "center", gap: 5, cursor: "pointer" }}
                  onClick={() => onNavigate(p)}
                >
                  <span className="swatch-bar" style={{ background: PLATFORM_META[p].cssVar, height: 9 }} />
                  {PLATFORM_META[p].navName} <strong>{fmtTok(live.today_tokens_by_platform[p])}</strong>
                </span>
              ))}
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
              <span className="kpi-label">本周期 Token</span>
              <span className="kpi-val num">{fmtTok(heroCurWeekTokens)}</span>
              <span className="kpi-sub num">{fmtUSD(heroCurWeekCost)}</span>
            </div>
          </div>
        </div>

        <div className="proportion-ruler" style={{ marginBottom: 0 }}>
          {STACK_ORDER.filter(
            (p) => activePids.includes(p) && live.today_tokens_by_platform[p] > 0
          ).map((p) => (
            <span
              key={p}
              style={{
                width: `${(live.today_tokens_by_platform[p] / todayTokSum) * 100}%`,
                background: PLATFORM_META[p].cssVar,
              }}
            />
          ))}
        </div>
      </section>

      <section className="band band-tight">
        <div className="band-head">
          <h2 className="band-title">过去 24 小时（30 分钟分箱）</h2>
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
          series={STACK_ORDER.map((p) => ({
            key: p,
            label: PLATFORM_META[p].name,
            color: PLATFORM_META[p].cssVar,
          }))}
          formatAxis={(v) =>
            metric === "cost" ? fmtUSDCompact(v) : metric === "tok" ? fmtTok(v) : fmtInt(v)
          }
          formatValue={(v) =>
            metric === "cost" ? fmtUSD(v) : metric === "tok" ? fmtTok(v) : fmtInt(v)
          }
          height={200}
          showLegend
          emptyText="过去 24 小时暂无调用"
        />
      </section>

      <section className="band">
        <div className="band-head">
          <h2 className="band-title">今日活跃会话</h2>
          <div style={{ display: "inline-flex", alignItems: "center", gap: 10 }}>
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
          <div style={{ padding: "12px 0", color: "var(--muted)", fontSize: 12.5 }}>今日暂无活跃会话</div>
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>平台</th>
                  <th style={{ textAlign: "left" }}>项目</th>
                  <th style={{ textAlign: "left" }}>会话</th>
                  <th style={{ textAlign: "left" }}>最近模型</th>
                  <th>调用</th>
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
                        <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                          <span className="swatch-bar" style={{ background: pm.cssVar, height: 10 }} />
                          {pm.navName}
                        </span>
                      </td>
                      <td className="cell-proj" title={s.project}>{shortProject(s.project)}</td>
                      <td className="cell-ellipsis" title={s.title}>{s.title || s.session_id.slice(0, 12)}</td>
                      <td style={{ textAlign: "left" }}>{s.model}</td>
                      <td className="num">{fmtInt(s.calls)}</td>
                      <td className="num"><strong>{fmtTok(s.tokens)}</strong></td>
                      <td className="num" style={{ color: "var(--ink-2)" }}>{fmtUSD(s.cost)}</td>
                      <td className="num" style={{ color: "var(--muted)" }}>{fmtRelative(s.last_ts_ms, nowMs)}</td>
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
        <div>
          <div className="event-row head-row">
            <span>时间</span>
            <span>平台</span>
            <span>模型</span>
            <span>项目 / 会话</span>
            <span style={{ textAlign: "right" }}>Token</span>
            <span style={{ textAlign: "right" }}>费用</span>
          </div>
          {filteredEvents.map((ev, i) => {
            const pm = PLATFORM_META[ev.platform];
            const totalTok = ev.input + ev.cache_read + ev.cache_write + ev.output;
            const isFresh = nowMs - ev.ts_ms < 90_000;
            return (
              <div key={`${ev.ts_ms}-${ev.platform}-${i}`} className="event-row">
                <span className="mono" style={{ fontSize: 11.5, color: isFresh ? "var(--live)" : "var(--muted)" }}>
                  {ev.time_label}
                </span>
                <span style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                  <span className="swatch-bar" style={{ background: pm.cssVar, height: 10 }} />
                  {pm.short}
                </span>
                <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {ev.model}
                  {ev.effort && ev.effort !== "未记录" && (
                    <span style={{ color: "var(--muted)", fontSize: 11, marginLeft: 6 }}>{ev.effort}</span>
                  )}
                </span>
                <span
                  style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", color: "var(--ink-2)" }}
                  title={`${ev.project} · ${ev.session_title}`}
                >
                  <span style={{ color: "var(--muted)" }}>{shortProject(ev.project)}</span>
                  {ev.session_title ? ` · ${ev.session_title}` : ""}
                </span>
                <span className="num" style={{ textAlign: "right", fontWeight: 600 }}>
                  {fmtTok(totalTok)}
                </span>
                <span className="num" style={{ textAlign: "right", color: "var(--ink-2)" }}>
                  {fmtUSD(ev.cost, ev.cost < 0.01 ? 4 : 2)}
                </span>
              </div>
            );
          })}
        </div>
      </section>
    </div>
  );
}
