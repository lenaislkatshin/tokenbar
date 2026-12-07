import { useMemo } from "react";
import { DashboardSnapshot, RangeKey } from "../types";
import {
  addDaysIso,
  fmtDurationShort,
  fmtInt,
  fmtSessionTime,
  fmtTok,
  fmtUSD,
  PLATFORM_META,
  shortProject,
  weekdayFromIso,
} from "../utils/format";
import {
  assignModelColors,
  buildAgentTrendBins,
  buildSessionHisto,
  EfficiencyList,
  ModelRankItem,
  TokenBreakdownPane,
} from "../components/AgentAnalytics";
import {
  AgentCoreSections,
  AgentFilterBar,
  AgentSessionsBand,
  KvMetricList,
  RankBarList,
  useAgentDetailState,
} from "../components/AgentDetailShell";
import { TipCard, useTip } from "../components/Tooltip";

type TokMode = "all" | "in" | "cr" | "cw" | "out";

export function ClaudeView({
  data,
  onOpenModels,
}: {
  data: DashboardSnapshot;
  onOpenModels: (range: RangeKey) => void;
}) {
  const D = data.claude;
  const st = useAgentDetailState<TokMode>(D.day_count, "all");
  const tip = useTip();

  const agg = useMemo(() => {
    const pickTok = (inp: number, cw5: number, cw1: number, cr: number, out: number) => {
      if (st.tokMode === "in") return inp;
      if (st.tokMode === "cr") return cr;
      if (st.tokMode === "cw") return cw5 + cw1;
      if (st.tokMode === "out") return out;
      return inp + cw5 + cw1 + cr + out;
    };

    const dailyAll = new Map<number, number>();
    const dailyByModel = new Map<number, Map<string, number>>();
    const matrix: number[][] = Array.from({ length: 7 }, () => Array(24).fill(0));
    let reqs = 0,
      inp = 0,
      cw5 = 0,
      cw1 = 0,
      cr = 0,
      out = 0,
      cost = 0,
      ci = 0,
      ccr = 0,
      ccw = 0,
      co = 0,
      cacheSavedUsd = 0,
      tpsOut = 0,
      tpsMs = 0;

    const activeDays = new Set<number>();
    const modelAgg = new Map<number, { n: number; tok: number; cost: number }>();
    const projAgg = new Map<number, { tok: number; cost: number; reqs: number }>();

    for (const r of D.usage) {
      const [
        dIdx,
        hr,
        pIdx,
        mIdx,
        n,
        uIn,
        uCw5,
        uCw1,
        uCr,
        uOut,
        uCost,
        uCi,
        uCcr,
        uCcw,
        uCo,
        uSaved,
        uTpsOut,
        uTpsMs,
      ] = r;
      const mVal =
        st.metric === "cost"
          ? uCost
          : st.metric === "reqs"
            ? n
            : st.metric === "tokens"
              ? pickTok(uIn, uCw5, uCw1, uCr, uOut)
              : 0;
      if (mVal > 0) dailyAll.set(dIdx, (dailyAll.get(dIdx) || 0) + mVal);
      if (dIdx < st.minDay) continue;

      reqs += n;
      inp += uIn;
      cw5 += uCw5;
      cw1 += uCw1;
      cr += uCr;
      out += uOut;
      cost += uCost;
      ci += uCi;
      ccr += uCcr;
      ccw += uCcw;
      co += uCo;
      cacheSavedUsd += uSaved;
      tpsOut += uTpsOut;
      tpsMs += uTpsMs;

      const uTok = uIn + uCw5 + uCw1 + uCr + uOut;
      if (uTok > 0) activeDays.add(dIdx);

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

      const mb = modelAgg.get(mIdx) || { n: 0, tok: 0, cost: 0 };
      mb.n += n;
      mb.tok += uTok;
      mb.cost += uCost;
      modelAgg.set(mIdx, mb);

      const pb = projAgg.get(pIdx) || { tok: 0, cost: 0, reqs: 0 };
      pb.tok += uTok;
      pb.cost += uCost;
      pb.reqs += n;
      projAgg.set(pIdx, pb);
    }

    let prompts = 0;
    const entryAgg = new Map<number, number>();
    for (const [dIdx, hr, , entIdx, cnt] of D.prompts) {
      if (st.metric === "prompts") dailyAll.set(dIdx, (dailyAll.get(dIdx) || 0) + cnt);
      if (dIdx < st.minDay) continue;
      prompts += cnt;
      entryAgg.set(entIdx, (entryAgg.get(entIdx) || 0) + cnt);
      if (st.metric === "prompts") {
        matrix[weekdayFromIso(addDaysIso(D.first_day, dIdx))][hr] += cnt;
      }
    }

    let activeMin = 0;
    for (const [dIdx, hr, , mins] of D.active) {
      if (st.metric === "active") dailyAll.set(dIdx, (dailyAll.get(dIdx) || 0) + mins);
      if (dIdx < st.minDay) continue;
      activeMin += mins;
      if (st.metric === "active") {
        matrix[weekdayFromIso(addDaysIso(D.first_day, dIdx))][hr] += mins;
      }
    }

    let linesAdded = 0,
      linesRemoved = 0;
    for (const [dIdx, , , add, rem] of D.lines) {
      if (dIdx < st.minDay) continue;
      linesAdded += add;
      linesRemoved += rem;
    }

    let totalTools = 0;
    const toolAgg = new Map<number, number>();
    for (const [dIdx, , tIdx, cnt] of D.tool_calls) {
      if (dIdx < st.minDay) continue;
      totalTools += cnt;
      toolAgg.set(tIdx, (toolAgg.get(tIdx) || 0) + cnt);
    }

    const effAgg = new Map<number, number>();
    for (const [dIdx, , eIdx, cnt] of D.effort_calls) {
      if (dIdx < st.minDay) continue;
      effAgg.set(eIdx, (effAgg.get(eIdx) || 0) + cnt);
    }

    const ev = { interrupts: 0, api_errors: 0, compactions: 0, refusals: 0, images: 0 };
    for (const [dIdx, e0, e1, e2, e3, e4] of D.events) {
      if (dIdx < st.minDay) continue;
      ev.interrupts += e0;
      ev.api_errors += e1;
      ev.compactions += e2;
      ev.refusals += e3;
      ev.images += e4;
    }

    const activeSess = new Set<number>();
    for (const [dIdx, sIdx] of D.session_days) {
      if (dIdx < st.minDay) continue;
      activeSess.add(sIdx);
    }

    const modelRows = Array.from(modelAgg.entries())
      .map(([idx, v]) => ({ key: String(idx), name: D.models[idx] || "未知", ...v }))
      .sort((a, b) => b.tok - a.tok);

    const { colorMap, series: modelSeries } = assignModelColors(
      modelRows.map((m) => ({ key: m.key, label: m.name })),
      "claude"
    );

    const byModel = st.metric === "tokens" || st.metric === "cost" || st.metric === "reqs";
    const trend = buildAgentTrendBins({
      firstDay: D.first_day,
      dayCount: D.day_count,
      minDay: st.minDay,
      grain: st.grain,
      byModel,
      dailyTotal: dailyAll,
      dailyByModel,
      modelSeries,
      fallbackSeries: {
        key: "cl",
        label: PLATFORM_META.claude.name,
        color: PLATFORM_META.claude.cssVar,
        glyph: "claude",
      },
    });

    const histo = buildSessionHisto(D.sessions, st.range === "all" ? null : activeSess);

    return {
      dailyAll,
      matrix,
      reqs,
      inp,
      cw5,
      cw1,
      cr,
      out,
      cost,
      ci,
      ccr,
      ccw,
      co,
      prompts,
      activeMin,
      linesAdded,
      linesRemoved,
      totalTools,
      ev,
      cacheSavedUsd,
      tpsOut,
      tpsMs,
      activeSessSet: activeSess,
      sessionsCount: activeSess.size,
      activeDays: activeDays.size,
      bins: trend.bins,
      trendSeries: trend.series,
      colorMap,
      histo,
      modelRows,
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
      effRows: Array.from(effAgg.entries())
        .map(([idx, cnt]) => ({ name: D.efforts[idx] || "未记录", cnt }))
        .sort((a, b) => b.cnt - a.cnt),
      entryRows: Array.from(entryAgg.entries())
        .map(([idx, cnt]) => ({ name: D.entries[idx] || "其他", cnt }))
        .sort((a, b) => b.cnt - a.cnt),
    };
  }, [D, st.range, st.minDay, st.metric, st.tokMode, st.grain]);

  const filteredSessions = useMemo(() => {
    const q = st.sessSearch.trim().toLowerCase();
    return D.sessions
      .filter((s, idx) => {
        if (st.range !== "all" && !agg.activeSessSet.has(idx)) return false;
        if (!q) return true;
        const proj = (D.projects[s.proj_idx] || "").toLowerCase();
        return proj.includes(q) || s.title.toLowerCase().includes(q);
      })
      .sort((a, b) => {
        if (st.sessSort === "tokens") {
          return (
            b.in + b.cw_5m + b.cw_1h + b.cr + b.out - (a.in + a.cw_5m + a.cw_1h + a.cr + a.out)
          );
        }
        if (st.sessSort === "recent") {
          return b.day_idx - a.day_idx || b.hour - a.hour || b.minute - a.minute;
        }
        if (st.sessSort === "reqs") return b.reqs - a.reqs;
        if (st.sessSort === "active") return b.active_min - a.active_min;
        return b.cost - a.cost;
      });
  }, [D.sessions, D.projects, st.range, agg.activeSessSet, st.sessSearch, st.sessSort]);

  const rawIn = agg.inp + agg.cw5 + agg.cw1 + agg.cr;
  const totalTok = rawIn + agg.out;
  const cacheHit = rawIn > 0 ? (agg.cr / rawIn) * 100 : 0;
  const totalEff = Math.max(
    1,
    agg.effRows.reduce((a, b) => a + b.cnt, 0)
  );

  const modelRankItems: ModelRankItem[] = useMemo(
    () =>
      agg.modelRows.map((r) => ({
        key: r.key,
        label: r.name,
        color: agg.colorMap.get(r.key) || PLATFORM_META.claude.cssVar,
        tok: r.tok,
        cost: r.cost,
        reqs: r.n,
      })),
    [agg.modelRows, agg.colorMap]
  );

  const breakdownPane = (
    <TokenBreakdownPane
      platform="claude"
      totalTok={totalTok}
      totalCost={agg.cost}
      parts={[
        { label: "输出", tok: agg.out, cost: agg.co, role: "output" },
        {
          label: "未缓存输入",
          tok: agg.inp + agg.cw5 + agg.cw1,
          cost: agg.ci + agg.ccw,
          role: "input",
          detail:
            agg.cw5 + agg.cw1 > 0
              ? `常规输入 ${fmtTok(agg.inp)} (${fmtUSD(agg.ci)}) · 缓存写 ${fmtTok(agg.cw5 + agg.cw1)} (${fmtUSD(agg.ccw)})`
              : undefined,
        },
        { label: "缓存读", tok: agg.cr, cost: agg.ccr, role: "cache_read" },
      ]}
    />
  );

  const efficiencyPane = (
    <EfficiencyList
      totalTok={totalTok}
      nonCachedIn={agg.inp + agg.cw5 + agg.cw1}
      totalOut={agg.out}
      totalCr={agg.cr}
      reqs={agg.reqs}
      cost={agg.cost}
      prompts={agg.prompts}
      sessionsCount={agg.sessionsCount}
      activeMin={agg.activeMin}
      cacheSavedUsd={agg.cacheSavedUsd}
      tpsOut={agg.tpsOut}
      tpsMs={agg.tpsMs}
    />
  );

  const eventsPane = (
    <KvMetricList
      title="运行事件与入口"
      rows={[
        { label: "代码增删", val: `+${fmtInt(agg.linesAdded)} / -${fmtInt(agg.linesRemoved)}` },
        { label: "手动中断", val: fmtInt(agg.ev.interrupts) },
        { label: "API 错误", val: fmtInt(agg.ev.api_errors) },
        { label: "上下文压缩", val: fmtInt(agg.ev.compactions) },
        { label: "拒绝回退", val: fmtInt(agg.ev.refusals) },
        { label: "含截图提问", val: fmtInt(agg.ev.images) },
        {
          label: "主要入口",
          val: agg.entryRows[0] ? agg.entryRows[0].name : "—",
          tip: agg.entryRows[0] ? (
            <TipCard rows={[{ label: "提问次数", value: `${fmtInt(agg.entryRows[0].cnt)} 次` }]} />
          ) : undefined,
        },
      ]}
    />
  );

  return (
    <div className="sheet">
      <AgentFilterBar<TokMode>
        accentVar={PLATFORM_META.claude.cssVar}
        range={st.range}
        onRangeChange={st.setRange}
        metric={st.metric}
        onMetricChange={st.setMetric}
        tokMode={st.tokMode}
        onTokModeChange={st.setTokMode}
        tokModeOptions={[
          { value: "all", label: "全部" },
          { value: "in", label: "输入" },
          { value: "cr", label: "缓存读" },
          { value: "cw", label: "缓存写" },
          { value: "out", label: "输出" },
        ]}
      />

      <AgentCoreSections
        platform="claude"
        accentVar={PLATFORM_META.claude.cssVar}
        firstDay={D.first_day}
        dayCount={D.day_count}
        range={st.range}
        minDay={st.minDay}
        grain={st.grain}
        onGrainChange={st.setGrain}
        totalTok={totalTok}
        activeDays={agg.activeDays}
        cost={agg.cost}
        reqs={agg.reqs}
        sessionsCount={agg.sessionsCount}
        prompts={agg.prompts}
        activeMin={agg.activeMin}
        cacheHit={cacheHit}
        totalCr={agg.cr}
        bins={agg.bins}
        trendSeries={agg.trendSeries}
        dailyAll={agg.dailyAll}
        matrix={agg.matrix}
        histo={agg.histo}
        modelRankBy={st.modelRankBy}
        modelRankItems={modelRankItems}
        projRows={agg.projRows}
        toolRows={agg.toolRows}
        totalTools={agg.totalTools}
        formatAxis={st.formatAxis}
        formatMetric={st.formatMetric}
        axisMode={st.axisMode}
        onOpenModels={onOpenModels}
      />

      {agg.effRows.length > 0 ? (
        <>
          <section className="band">
            <div className="split-2">
              {breakdownPane}
              {efficiencyPane}
            </div>
          </section>
          <section className="band">
            <div className="split-2">
              <RankBarList
                title="推理强度"
                accentVar={PLATFORM_META.claude.cssVar}
                items={agg.effRows.map((e) => ({
                  key: e.name,
                  label: e.name,
                  tip: (
                    <TipCard
                      title={e.name}
                      accent={PLATFORM_META.claude.cssVar}
                      badge={`${((e.cnt / totalEff) * 100).toFixed(0)}%`}
                      rows={[{ label: "使用次数", value: `${fmtInt(e.cnt)} 次` }]}
                    />
                  ),
                  value: e.cnt,
                  right: <strong>{fmtInt(e.cnt)}</strong>,
                }))}
              />
              {eventsPane}
            </div>
          </section>
        </>
      ) : (
        <section className="band">
          <div className="split-3">
            {breakdownPane}
            {efficiencyPane}
            {eventsPane}
          </div>
        </section>
      )}

      <AgentSessionsBand
        sessions={filteredSessions}
        search={st.sessSearch}
        onSearchChange={st.setSessSearch}
        sort={st.sessSort}
        onSortChange={st.setSessSort}
        headers={
          <>
            <th>时间</th>
            <th className="text-left">项目</th>
            <th className="text-left">会话</th>
            <th>提问</th>
            <th>请求</th>
            <th>时长</th>
            <th>Token</th>
            <th>费用</th>
          </>
        }
        renderRow={(s) => {
          const proj = D.projects[s.proj_idx] || "未记录项目";
          return (
            <tr key={s.id}>
              <td className="num text-data-muted">
                {fmtSessionTime(D.first_day, s.day_idx, s.hour, s.minute)}
              </td>
              <td className="cell-proj" {...tip.bind(proj)}>
                {shortProject(proj)}
              </td>
              <td className="cell-ellipsis" {...tip.bind(s.title, { onlyWhenTruncated: true })}>
                {s.title}
              </td>
              <td className="num text-ink2">{fmtInt(s.prompts)}</td>
              <td className="num text-ink2">{fmtInt(s.reqs)}</td>
              <td className="num text-ink2">{fmtDurationShort(s.active_min)}</td>
              <td className="num">
                <strong>{fmtTok(s.in + s.cw_5m + s.cw_1h + s.cr + s.out)}</strong>
              </td>
              <td className="num">{fmtUSD(s.cost)}</td>
            </tr>
          );
        }}
      />
    </div>
  );
}
