import { useMemo, useRef, useState } from "react";
import { DashboardSnapshot } from "../types";
import {
  addDaysIso,
  fmtDuration,
  fmtDurationShort,
  fmtInt,
  fmtTok,
  fmtUSD,
  fmtUSDCompact,
  shortProject,
  weekdayFromIso,
} from "../utils/format";
import { CalendarHeatmap } from "../components/CalendarHeatmap";
import { SegmentedControl } from "../components/SegmentedControl";
import { StackedBarChart } from "../components/StackedBarChart";
import { WeekdayHourMatrix } from "../components/WeekdayHourMatrix";
import {
  AgentSummaryRibbon,
  assignModelColors,
  buildAgentTrendBins,
  buildSessionHisto,
  EfficiencyList,
  ModelRankPane,
  SessionLengthChart,
  TokenBreakdownPane,
} from "../components/AgentAnalytics";

type RangeId = "all" | "90" | "30" | "7" | "1";
type MetricId = "tokens" | "cost" | "reqs" | "prompts" | "active";
type TokMode = "all" | "in" | "cr" | "out";
type Grain = "daily" | "weekly";
type TableTab = "sessions" | "models";
type SessSort = "tokens" | "cost" | "recent" | "reqs" | "active";

export function DshView({ data }: { data: DashboardSnapshot }) {
  const D = data.dsh;
  const [range, setRange] = useState<RangeId>("all");
  const [metric, setMetric] = useState<MetricId>("tokens");
  const [tokMode, setTokMode] = useState<TokMode>("all");
  const [grain, setGrain] = useState<Grain>("daily");
  const [tableTab, setTableTab] = useState<TableTab>("sessions");
  const [sessSearch, setSessSearch] = useState("");
  const [sessSort, setSessSort] = useState<SessSort>("tokens");
  const tableRef = useRef<HTMLElement | null>(null);

  const openModelTable = () => {
    setTableTab("models");
    requestAnimationFrame(() => tableRef.current?.scrollIntoView({ behavior: "smooth", block: "start" }));
  };

  const minDay = useMemo(() => {
    if (range === "all") return 0;
    return Math.max(0, D.day_count - Number(range));
  }, [range, D.day_count]);

  const pickTok = (inp: number, cr: number, cw: number, out: number) => {
    if (tokMode === "in") return inp;
    if (tokMode === "cr") return cr;
    if (tokMode === "out") return out;
    return inp + cr + cw + out;
  };

  const agg = useMemo(() => {
    const dailyAll = new Map<number, number>();
    const dailyByModel = new Map<number, Map<string, number>>();
    const matrix: number[][] = Array.from({ length: 7 }, () => Array(24).fill(0));
    let reqs = 0,
      inp = 0,
      cr = 0,
      cw = 0,
      out = 0,
      cost = 0,
      ci = 0,
      ccr = 0,
      ccw = 0,
      co = 0,
      cacheSavedUsd = 0;

    const activeDays = new Set<number>();
    const modelAgg = new Map<
      number,
      { n: number; in: number; cr: number; cw: number; out: number; cost: number; ci: number; ccr: number }
    >();
    const provAgg = new Map<number, { n: number; cost: number; tok: number }>();
    const projAgg = new Map<number, { tok: number; cost: number; reqs: number; prompts: number }>();

    for (const r of D.usage) {
      const [dIdx, hr, pIdx, mIdx, provIdx, n, uIn, uCr, uCw, uOut, uCost, uCi, uCcr, uCcw, uCo, uSaved] = r;
      const mVal =
        metric === "cost"
          ? uCost
          : metric === "reqs"
            ? n
            : metric === "tokens"
              ? pickTok(uIn, uCr, uCw, uOut)
              : 0;
      if (mVal > 0) dailyAll.set(dIdx, (dailyAll.get(dIdx) || 0) + mVal);
      if (dIdx < minDay) continue;

      reqs += n;
      inp += uIn;
      cr += uCr;
      cw += uCw;
      out += uOut;
      cost += uCost;
      ci += uCi;
      ccr += uCcr;
      ccw += uCcw;
      co += uCo;
      cacheSavedUsd += uSaved;

      const mKey = String(mIdx);
      if (mVal > 0) {
        matrix[weekdayFromIso(addDaysIso(D.first_day, dIdx))][hr] += mVal;
        let dm = dailyByModel.get(dIdx);
        if (!dm) {
          dm = new Map();
          dailyByModel.set(dIdx, dm);
        }
        dm.set(mKey, (dm.get(mKey) || 0) + mVal);
      }

      const mb = modelAgg.get(mIdx) || { n: 0, in: 0, cr: 0, cw: 0, out: 0, cost: 0, ci: 0, ccr: 0 };
      mb.n += n;
      mb.in += uIn;
      mb.cr += uCr;
      mb.cw += uCw;
      mb.out += uOut;
      mb.cost += uCost;
      mb.ci += uCi;
      mb.ccr += uCcr;
      modelAgg.set(mIdx, mb);

      const uTok = uIn + uCr + uCw + uOut;
      if (uTok > 0) activeDays.add(dIdx);
      const pvb = provAgg.get(provIdx) || { n: 0, cost: 0, tok: 0 };
      pvb.n += n;
      pvb.cost += uCost;
      pvb.tok += uTok;
      provAgg.set(provIdx, pvb);

      const pb = projAgg.get(pIdx) || { tok: 0, cost: 0, reqs: 0, prompts: 0 };
      pb.tok += uTok;
      pb.cost += uCost;
      pb.reqs += n;
      projAgg.set(pIdx, pb);
    }

    let prompts = 0;
    for (const [dIdx, hr, pIdx, cnt] of D.prompts) {
      if (metric === "prompts") dailyAll.set(dIdx, (dailyAll.get(dIdx) || 0) + cnt);
      if (dIdx < minDay) continue;
      prompts += cnt;
      const pb = projAgg.get(pIdx) || { tok: 0, cost: 0, reqs: 0, prompts: 0 };
      pb.prompts += cnt;
      projAgg.set(pIdx, pb);
      if (metric === "prompts") {
        matrix[weekdayFromIso(addDaysIso(D.first_day, dIdx))][hr] += cnt;
      }
    }

    let activeMin = 0;
    for (const [dIdx, hr, , mins] of D.active) {
      if (metric === "active") dailyAll.set(dIdx, (dailyAll.get(dIdx) || 0) + mins);
      if (dIdx < minDay) continue;
      activeMin += mins;
      if (metric === "active") {
        matrix[weekdayFromIso(addDaysIso(D.first_day, dIdx))][hr] += mins;
      }
    }

    let totalTools = 0;
    const toolAgg = new Map<number, number>();
    for (const [dIdx, , tIdx, cnt] of D.tool_calls) {
      if (dIdx < minDay) continue;
      totalTools += cnt;
      toolAgg.set(tIdx, (toolAgg.get(tIdx) || 0) + cnt);
    }

    const ev = { retries: 0, compactions: 0, aborts: 0, errors: 0 };
    for (const [dIdx, r0, r1, r2, r3] of D.events) {
      if (dIdx < minDay) continue;
      ev.retries += r0;
      ev.compactions += r1;
      ev.aborts += r2;
      ev.errors += r3;
    }

    const activeSess = new Set<number>();
    for (const [dIdx, sIdx] of D.session_days) {
      if (dIdx < minDay) continue;
      activeSess.add(sIdx);
    }

    const modelRows = Array.from(modelAgg.entries())
      .map(([idx, v]) => ({ key: String(idx), name: D.models[idx] || "unknown", ...v }))
      .sort((a, b) => b.in + b.cr + b.cw + b.out - (a.in + a.cr + a.cw + a.out));

    const { colorMap, series: modelSeries } = assignModelColors(
      modelRows.map((m) => ({ key: m.key, label: m.name })),
      "dsh"
    );

    const byModel = metric === "tokens" || metric === "cost" || metric === "reqs";
    const trend = buildAgentTrendBins({
      firstDay: D.first_day,
      dayCount: D.day_count,
      minDay,
      grain,
      byModel,
      dailyTotal: dailyAll,
      dailyByModel,
      modelSeries,
      fallbackSeries: { key: "dsh", label: "DeepSeek Harness", color: "var(--dsh)" },
    });

    const histo = buildSessionHisto(D.sessions, range === "all" ? null : activeSess);

    return {
      dailyAll,
      matrix,
      histo,
      reqs,
      inp,
      cr,
      cw,
      out,
      cost,
      ci,
      ccr,
      ccw,
      co,
      prompts,
      activeMin,
      totalTools,
      ev,
      cacheSavedUsd,
      activeSessSet: activeSess,
      sessionsCount: activeSess.size,
      activeDays: activeDays.size,
      bins: trend.bins,
      trendSeries: trend.series,
      colorMap,
      modelRows,
      provRows: Array.from(provAgg.entries())
        .map(([idx, v]) => ({ name: D.providers[idx] || "未知", ...v }))
        .sort((a, b) => b.tok - a.tok),
      projRows: Array.from(projAgg.entries())
        .map(([idx, v]) => ({ name: D.projects[idx] || "未记录项目", ...v }))
        .sort((a, b) => b.tok - a.tok),
      toolRows: Array.from(toolAgg.entries())
        .map(([idx, cnt]) => ({
          name: D.tools[idx]?.[0] || "unknown",
          cat: D.tools[idx]?.[1] || "其他",
          cnt,
        }))
        .sort((a, b) => b.cnt - a.cnt),
    };
  }, [D, range, minDay, metric, tokMode, grain]);

  const filteredSessions = useMemo(() => {
    const q = sessSearch.trim().toLowerCase();
    return D.sessions
      .filter((s, idx) => {
        if (range !== "all" && !agg.activeSessSet.has(idx)) return false;
        if (!q) return true;
        const proj = (D.projects[s.proj_idx] || "").toLowerCase();
        return proj.includes(q) || s.title.toLowerCase().includes(q);
      })
      .sort((a, b) => {
        if (sessSort === "tokens") return b.in + b.cr + b.cw + b.out - (a.in + a.cr + a.cw + a.out);
        if (sessSort === "recent") return b.day_idx - a.day_idx || b.hour - a.hour;
        if (sessSort === "reqs") return b.reqs - a.reqs;
        if (sessSort === "active") return b.active_min - a.active_min;
        return b.cost - a.cost;
      });
  }, [D.sessions, D.projects, range, agg.activeSessSet, sessSearch, sessSort]);

  const formatMetric = (v: number) =>
    metric === "cost"
      ? fmtUSD(v)
      : metric === "tokens"
        ? fmtTok(v)
        : metric === "active"
          ? fmtDuration(v)
          : fmtInt(v);
  const formatAxis = (v: number) =>
    metric === "cost"
      ? fmtUSDCompact(v)
      : metric === "tokens"
        ? fmtTok(v)
        : metric === "active"
          ? fmtDurationShort(v)
          : fmtInt(v);

  const rawIn = agg.inp + agg.cr + agg.cw;
  const totalTok = rawIn + agg.out;
  const tokSum = Math.max(1, totalTok);
  const cacheHit = rawIn > 0 ? (agg.cr / rawIn) * 100 : 0;
  const maxProv = Math.max(1, ...agg.provRows.map((r) => r.tok));
  const maxProj = Math.max(1, ...agg.projRows.map((r) => r.tok));
  const maxTool = Math.max(1, ...agg.toolRows.map((r) => r.cnt));
  const modelRankBy: "tokens" | "cost" | "reqs" =
    metric === "cost" ? "cost" : metric === "reqs" ? "reqs" : "tokens";

  return (
    <div className="sheet">
      <div className="filter-bar">
        <div className="filter-group">
          <SegmentedControl<RangeId>
            value={range}
            onChange={setRange}
            options={[
              { value: "all", label: `全部 (${D.day_count}天)` },
              { value: "90", label: "90 天" },
              { value: "30", label: "30 天" },
              { value: "7", label: "7 天" },
              { value: "1", label: "今日" },
            ]}
          />
          <SegmentedControl<MetricId>
            value={metric}
            onChange={setMetric}
            options={[
              { value: "tokens", label: "Token" },
              { value: "cost", label: "费用" },
              { value: "reqs", label: "请求" },
              { value: "prompts", label: "提问" },
              { value: "active", label: "时长" },
            ]}
          />
          {metric === "tokens" && (
            <SegmentedControl<TokMode>
              value={tokMode}
              onChange={setTokMode}
              options={[
                { value: "all", label: "全部" },
                { value: "in", label: "输入" },
                { value: "cr", label: "缓存" },
                { value: "out", label: "输出" },
              ]}
            />
          )}
        </div>
        <span className="band-meta num">{D.files_scanned} 个 .zstd 归档</span>
      </div>

      {/* 1. 紧凑摘要条 */}
      <AgentSummaryRibbon
        platformLabel="DeepSeek Harness"
        accentVar="var(--dsh)"
        totalTok={totalTok}
        activeDays={agg.activeDays}
        cost={agg.cost}
        reqs={agg.reqs}
        sessionsCount={agg.sessionsCount}
        prompts={agg.prompts}
        activeMin={agg.activeMin}
        cacheHit={cacheHit}
        totalCr={agg.cr}
      />

      {/* 2. 按模型堆叠趋势 + 模型排名（首屏同色对照） */}
      <section className="band band-tight">
        <div className="split-main">
          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">
                {grain === "daily" ? "每日趋势" : "按周趋势"}
                {agg.trendSeries.length > 1 && (
                  <span className="band-meta" style={{ fontWeight: 400, marginLeft: 8 }}>按模型</span>
                )}
              </h2>
              <SegmentedControl<Grain>
                value={grain}
                onChange={setGrain}
                options={[
                  { value: "daily", label: "按日" },
                  { value: "weekly", label: "按周" },
                ]}
              />
            </div>
            <StackedBarChart
              bins={agg.bins}
              series={agg.trendSeries}
              formatAxis={formatAxis}
              formatValue={formatMetric}
              height={202}
              viewWidth={580}
              showLegend
            />
          </div>

          <ModelRankPane
            rankBy={modelRankBy}
            onOpenTable={openModelTable}
            models={agg.modelRows.map((r) => ({
              key: r.key,
              label: r.name,
              color: agg.colorMap.get(r.key) || "var(--dsh)",
              tok: r.in + r.cr + r.cw + r.out,
              cost: r.cost,
              reqs: r.n,
            }))}
          />
        </div>
      </section>

      {/* 3. 活动日历（首屏核心） */}
      <section className="band band-tight">
        <div className="band-head">
          <h2 className="band-title">活动日历</h2>
        </div>
        <CalendarHeatmap
          firstDay={D.first_day}
          dayCount={D.day_count}
          dailyValues={agg.dailyAll}
          accentVar="var(--dsh)"
          formatValue={formatMetric}
          unitLabel="DeepSeek Harness 当日统计"
          minDayIdx={minDay}
        />
      </section>

      {/* 4. 星期 × 时段 + Token 构成 */}
      <section className="band">
        <div className="split-main">
          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">星期 × 时段</h2>
              <span className="band-meta num">{data.utc_offset}</span>
            </div>
            <WeekdayHourMatrix
              grid={agg.matrix}
              accentVar="var(--dsh)"
              formatValue={formatMetric}
              formatRowTotal={formatAxis}
            />
          </div>

          <TokenBreakdownPane
            totalTok={totalTok}
            metaNote="按 UTC 高峰/非高峰半价折算"
            parts={[
              { label: "缓存读", tok: agg.cr, cost: agg.ccr, color: "var(--cx)" },
              { label: "输出", tok: agg.out, cost: agg.co, color: "var(--dsh)" },
              ...(agg.cw > 0 ? [{ label: "缓存写", tok: agg.cw, cost: agg.ccw, color: "var(--ag)" }] : []),
              { label: "常规输入", tok: agg.inp, cost: agg.ci, color: "var(--muted)" },
            ]}
          />
        </div>
      </section>

      {/* 5. 项目 + 工具调用 */}
      <section className="band">
        <div className="split-2">
          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">项目</h2>
              <span className="band-meta num">{agg.projRows.length}</span>
            </div>
            <div className="rank-list">
              {agg.projRows.slice(0, 10).map((r) => (
                <div className="rank-item" key={r.name}>
                  <div className="rank-top">
                    <span className="rank-name" title={r.name}>{shortProject(r.name)}</span>
                    <span className="num">
                      <strong>{fmtTok(r.tok)}</strong>
                      <span style={{ color: "var(--muted)", fontSize: 11, marginLeft: 6 }}>
                        {fmtInt(r.reqs)} 次 · {fmtUSD(r.cost)}
                      </span>
                    </span>
                  </div>
                  <div className="hair-track">
                    <div className="hair-fill" style={{ width: `${(r.tok / maxProj) * 100}%`, background: "var(--dsh)" }} />
                  </div>
                </div>
              ))}
            </div>
          </div>

          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">工具调用</h2>
              <span className="band-meta num">{fmtInt(agg.totalTools)}</span>
            </div>
            <div className="rank-list">
              {agg.toolRows.slice(0, 10).map((r) => (
                <div className="rank-item" key={r.name}>
                  <div className="rank-top">
                    <span className="rank-name">
                      <span className="mono" style={{ fontSize: 11.5 }}>{r.name}</span>
                      <span style={{ color: "var(--muted)", fontSize: 11 }}>{r.cat}</span>
                    </span>
                    <span className="num">{fmtInt(r.cnt)}</span>
                  </div>
                  <div className="hair-track">
                    <div className="hair-fill" style={{ width: `${(r.cnt / maxTool) * 100}%`, background: "var(--dsh)" }} />
                  </div>
                </div>
              ))}
            </div>
          </div>
        </div>
      </section>

      {/* 6A. 效率与使用习惯：效率指标 + 会话长度分布 */}
      <section className="band">
        <div className="split-2">
          <EfficiencyList
            totalTok={totalTok}
            totalIn={agg.inp + agg.cw}
            totalOut={agg.out}
            totalCr={agg.cr}
            reqs={agg.reqs}
            cost={agg.cost}
            prompts={agg.prompts}
            sessionsCount={agg.sessionsCount}
            activeMin={agg.activeMin}
            cacheSavedUsd={agg.cacheSavedUsd}
          />
          <SessionLengthChart histo={agg.histo} sessionsCount={agg.sessionsCount} accentVar="var(--dsh)" />
        </div>
      </section>

      {/* 6B. 平台特征：推理通道 + 运行事件 */}
      <section className="band">
        <div className="split-2">
          <div className="pane">
            <div className="band-head"><h2 className="band-title">推理通道</h2></div>
            <div className="rank-list">
              {agg.provRows.map((r) => (
                <div className="rank-item" key={r.name}>
                  <div className="rank-top">
                    <span className="rank-name">{r.name}</span>
                    <span className="num">
                      <strong>{fmtTok(r.tok)}</strong>
                      <span style={{ color: "var(--muted)", fontSize: 11, marginLeft: 6 }}>
                        {fmtInt(r.n)} 次
                      </span>
                    </span>
                  </div>
                  <div className="hair-track">
                    <div className="hair-fill" style={{ width: `${(r.tok / maxProv) * 100}%`, background: "var(--dsh)" }} />
                  </div>
                </div>
              ))}
            </div>
          </div>

          <div className="pane">
            <div className="band-head"><h2 className="band-title">运行事件</h2></div>
            <div className="kv-list">
              {[
                { label: "请求重试", val: agg.ev.retries },
                { label: "上下文压缩", val: agg.ev.compactions },
                { label: "回合中止", val: agg.ev.aborts },
                { label: "报错次数", val: agg.ev.errors },
              ].map((ev) => (
                <div className="kv-row" key={ev.label}>
                  <span className="kv-label">{ev.label}</span>
                  <strong className="kv-val num">{fmtInt(ev.val)}</strong>
                </div>
              ))}
            </div>
          </div>
        </div>
      </section>

      {/* 7. 账表明细（会话明细 / 模型账表切换） */}
      <section className="band" ref={tableRef}>
        <div className="band-head">
          <SegmentedControl<TableTab>
            value={tableTab}
            onChange={setTableTab}
            options={[
              { value: "sessions", label: `会话明细 (${filteredSessions.length})` },
              { value: "models", label: `模型账表 (${agg.modelRows.length})` },
            ]}
          />
          {tableTab === "sessions" && (
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <input
                type="search"
                className="search-input"
                placeholder="筛选项目或会话…"
                value={sessSearch}
                onChange={(e) => setSessSearch(e.target.value)}
              />
              <SegmentedControl<SessSort>
                value={sessSort}
                onChange={setSessSort}
                options={[
                  { value: "tokens", label: "Token" },
                  { value: "cost", label: "费用" },
                  { value: "recent", label: "时间" },
                  { value: "reqs", label: "请求" },
                  { value: "active", label: "时长" },
                ]}
              />
            </div>
          )}
        </div>

        {tableTab === "sessions" ? (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>时间</th>
                  <th style={{ textAlign: "left" }}>项目</th>
                  <th style={{ textAlign: "left" }}>会话</th>
                  <th style={{ textAlign: "left" }}>通道</th>
                  <th style={{ textAlign: "left" }}>主模型</th>
                  <th>提问</th>
                  <th>请求</th>
                  <th>工具</th>
                  <th>时长</th>
                  <th>Token</th>
                  <th>费用</th>
                </tr>
              </thead>
              <tbody>
                {filteredSessions.slice(0, 80).map((s, i) => {
                  const iso = addDaysIso(D.first_day, s.day_idx);
                  const proj = D.projects[s.proj_idx] || "未记录";
                  const model = s.top_model_idx >= 0 ? D.models[s.top_model_idx] : "—";
                  const prov = s.top_prov_idx >= 0 ? D.providers[s.top_prov_idx] : "—";
                  return (
                    <tr key={i}>
                      <td className="num" style={{ color: "var(--muted)" }}>
                        {iso.slice(5)} {String(s.hour).padStart(2, "0")}时
                      </td>
                      <td className="cell-proj" title={proj}>{shortProject(proj)}</td>
                      <td className="cell-ellipsis" title={s.title}>{s.title}</td>
                      <td style={{ textAlign: "left" }}><span className="tag">{prov}</span></td>
                      <td style={{ textAlign: "left" }} className="num">{model}</td>
                      <td className="num">{fmtInt(s.prompts)}</td>
                      <td className="num">{fmtInt(s.reqs)}</td>
                      <td className="num">{fmtInt(s.tools)}</td>
                      <td className="num">{fmtDurationShort(s.active_min)}</td>
                      <td className="num"><strong>{fmtTok(s.in + s.cr + s.cw + s.out)}</strong></td>
                      <td className="num" style={{ color: "var(--ink-2)" }}>{fmtUSD(s.cost)}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>模型</th>
                  <th>总 Token</th>
                  <th>占比</th>
                  <th>请求</th>
                  <th>均次 Token</th>
                  <th>缓存命中</th>
                  <th>输入</th>
                  <th>缓存读</th>
                  <th>缓存写</th>
                  <th>输出</th>
                  <th>费用</th>
                </tr>
              </thead>
              <tbody>
                {agg.modelRows.map((r) => {
                  const mTok = r.in + r.cr + r.cw + r.out;
                  const mIn = r.in + r.cr + r.cw;
                  const mHit = mIn > 0 ? (r.cr / mIn) * 100 : 0;
                  const color = agg.colorMap.get(r.key) || "var(--dsh)";
                  return (
                    <tr key={r.name}>
                      <td style={{ fontWeight: 500 }}>
                        <span style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
                          <span className="swatch-bar" style={{ background: color, height: 10 }} />
                          {r.name}
                        </span>
                      </td>
                      <td className="num"><strong>{fmtTok(mTok)}</strong></td>
                      <td className="num" style={{ color: "var(--muted)" }}>{((mTok / tokSum) * 100).toFixed(1)}%</td>
                      <td className="num">{fmtInt(r.n)}</td>
                      <td className="num" style={{ color: "var(--ink-2)" }}>{fmtTok(r.n ? mTok / r.n : 0)}</td>
                      <td className="num" style={{ color: "var(--ink-2)" }}>{mHit.toFixed(1)}%</td>
                      <td className="num">{fmtTok(r.in)}</td>
                      <td className="num">{fmtTok(r.cr)}</td>
                      <td className="num">{fmtTok(r.cw)}</td>
                      <td className="num">{fmtTok(r.out)}</td>
                      <td className="num" style={{ color: "var(--ink-2)" }}>{fmtUSD(r.cost)}</td>
                    </tr>
                  );
                })}
              </tbody>
              <tfoot>
                <tr>
                  <td>合计</td>
                  <td className="num">{fmtTok(totalTok)}</td>
                  <td className="num">100%</td>
                  <td className="num">{fmtInt(agg.reqs)}</td>
                  <td className="num">{fmtTok(agg.reqs ? totalTok / agg.reqs : 0)}</td>
                  <td className="num">{cacheHit.toFixed(1)}%</td>
                  <td className="num">{fmtTok(agg.inp)}</td>
                  <td className="num">{fmtTok(agg.cr)}</td>
                  <td className="num">{fmtTok(agg.cw)}</td>
                  <td className="num">{fmtTok(agg.out)}</td>
                  <td className="num">{fmtUSD(agg.cost)}</td>
                </tr>
              </tfoot>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}
