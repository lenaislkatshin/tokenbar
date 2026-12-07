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

type TokMode = "all" | "in" | "cr" | "out" | "reason";

export function CodexView({
  data,
  onOpenModels,
}: {
  data: DashboardSnapshot;
  onOpenModels: (range: RangeKey) => void;
}) {
  const D = data.codex;
  const st = useAgentDetailState<TokMode>(D.day_count, "all");
  const tip = useTip();

  const agg = useMemo(() => {
    const pickTok = (inp: number, cr: number, cw: number, out: number, reason: number) => {
      if (st.tokMode === "reason") return reason;
      if (st.tokMode === "in") return inp;
      if (st.tokMode === "cr") return cr;
      if (st.tokMode === "out") return out;
      return inp + cr + cw + out;
    };

    const dailyAll = new Map<number, number>();
    const dailyByModel = new Map<number, Map<string, number>>();
    const matrix: number[][] = Array.from({ length: 7 }, () => Array(24).fill(0));
    let reqs = 0,
      inp = 0,
      cr = 0,
      cw = 0,
      out = 0,
      reason = 0,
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
    const effAgg = new Map<number, { n: number; tok: number; cost: number }>();
    const projAgg = new Map<number, { tok: number; cost: number; reqs: number }>();

    for (const r of D.usage) {
      const [
        dIdx,
        hr,
        pIdx,
        mIdx,
        eIdx,
        n,
        uIn,
        uCr,
        uCw,
        uOut,
        uReas,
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
              ? pickTok(uIn, uCr, uCw, uOut, uReas)
              : 0;
      if (mVal > 0) dailyAll.set(dIdx, (dailyAll.get(dIdx) || 0) + mVal);
      if (dIdx < st.minDay) continue;

      reqs += n;
      inp += uIn;
      cr += uCr;
      cw += uCw;
      out += uOut;
      reason += uReas;
      cost += uCost;
      ci += uCi;
      ccr += uCcr;
      ccw += uCcw;
      co += uCo;
      cacheSavedUsd += uSaved;
      tpsOut += uTpsOut;
      tpsMs += uTpsMs;

      const uTok = uIn + uCr + uCw + uOut;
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

      const eb = effAgg.get(eIdx) || { n: 0, tok: 0, cost: 0 };
      eb.n += n;
      eb.tok += uTok;
      eb.cost += uCost;
      effAgg.set(eIdx, eb);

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

    let totalTools = 0;
    const toolAgg = new Map<number, number>();
    for (const [dIdx, , tIdx, cnt] of D.tool_calls) {
      if (dIdx < st.minDay) continue;
      totalTools += cnt;
      toolAgg.set(tIdx, (toolAgg.get(tIdx) || 0) + cnt);
    }

    let autoReview = 0,
      compactions = 0,
      aborts = 0,
      evLongCtx = 0;
    for (const [dIdx, ar, cmp, ab, lc] of D.events) {
      if (dIdx < st.minDay) continue;
      autoReview += ar;
      compactions += cmp;
      aborts += ab;
      evLongCtx += lc;
    }

    const activeSess = new Set<number>();
    for (const [dIdx, sIdx] of D.session_days) {
      if (dIdx < st.minDay) continue;
      activeSess.add(sIdx);
    }

    const modelRows = Array.from(modelAgg.entries())
      .map(([idx, v]) => ({ key: String(idx), name: D.models[idx] || "unknown", ...v }))
      .sort((a, b) => b.tok - a.tok);

    const { colorMap, series: modelSeries } = assignModelColors(
      modelRows.map((m) => ({ key: m.key, label: m.name })),
      "codex"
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
        key: "cx",
        label: PLATFORM_META.codex.name,
        color: PLATFORM_META.codex.cssVar,
        glyph: "codex",
      },
    });

    const histo = buildSessionHisto(D.sessions, st.range === "all" ? null : activeSess);

    return {
      dailyAll,
      matrix,
      histo,
      reqs,
      inp,
      cr,
      cw,
      out,
      reason,
      cost,
      ci,
      ccr,
      ccw,
      co,
      prompts,
      activeMin,
      totalTools,
      autoReview,
      compactions,
      aborts,
      evLongCtx,
      cacheSavedUsd,
      tpsOut,
      tpsMs,
      activeSessSet: activeSess,
      sessionsCount: activeSess.size,
      activeDays: activeDays.size,
      bins: trend.bins,
      trendSeries: trend.series,
      colorMap,
      modelRows,
      effRows: Array.from(effAgg.entries())
        .map(([idx, v]) => ({ name: D.efforts[idx] || "未记录", ...v }))
        .sort((a, b) => b.tok - a.tok),
      entryRows: Array.from(entryAgg.entries())
        .map(([idx, cnt]) => ({ name: D.entries[idx] || "其他", cnt }))
        .sort((a, b) => b.cnt - a.cnt),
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
        if (st.sessSort === "tokens")
          return b.in + b.cr + b.cw + b.out - (a.in + a.cr + a.cw + a.out);
        if (st.sessSort === "recent") {
          return b.day_idx - a.day_idx || b.hour - a.hour || b.minute - a.minute;
        }
        if (st.sessSort === "reqs") return b.reqs - a.reqs;
        if (st.sessSort === "active") return b.active_min - a.active_min;
        return b.cost - a.cost;
      });
  }, [D.sessions, D.projects, st.range, agg.activeSessSet, st.sessSearch, st.sessSort]);

  const rawIn = agg.inp + agg.cr + agg.cw;
  const totalTok = rawIn + agg.out;
  const cacheHit = rawIn > 0 ? (agg.cr / rawIn) * 100 : 0;
  const reasonShare = agg.out > 0 ? (agg.reason / agg.out) * 100 : 0;

  const modelRankItems: ModelRankItem[] = useMemo(
    () =>
      agg.modelRows.map((r) => ({
        key: r.key,
        label: r.name,
        color: agg.colorMap.get(r.key) || PLATFORM_META.codex.cssVar,
        tok: r.tok,
        cost: r.cost,
        reqs: r.n,
      })),
    [agg.modelRows, agg.colorMap]
  );

  return (
    <div className="sheet">
      <AgentFilterBar<TokMode>
        accentVar={PLATFORM_META.codex.cssVar}
        range={st.range}
        onRangeChange={st.setRange}
        metric={st.metric}
        onMetricChange={st.setMetric}
        tokMode={st.tokMode}
        onTokModeChange={st.setTokMode}
        tokModeOptions={[
          { value: "all", label: "全部" },
          { value: "in", label: "输入" },
          { value: "cr", label: "缓存" },
          { value: "out", label: "输出" },
          { value: "reason", label: "推理" },
        ]}
      />

      <AgentCoreSections
        platform="codex"
        accentVar={PLATFORM_META.codex.cssVar}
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

      <section className="band">
        <div className="split-2">
          <TokenBreakdownPane
            platform="codex"
            totalTok={totalTok}
            totalCost={agg.cost}
            parts={[
              {
                label: "输出",
                tok: agg.out,
                cost: agg.co,
                role: "output",
                detail: agg.reason > 0 ? `其中推理占输出 ${reasonShare.toFixed(1)}%` : undefined,
              },
              {
                label: "未缓存输入",
                tok: agg.inp + agg.cw,
                cost: agg.ci + agg.ccw,
                role: "input",
                detail:
                  agg.cw > 0
                    ? `常规输入 ${fmtTok(agg.inp)} (${fmtUSD(agg.ci)}) · 缓存写 ${fmtTok(agg.cw)} (${fmtUSD(agg.ccw)})`
                    : undefined,
              },
              { label: "缓存读", tok: agg.cr, cost: agg.ccr, role: "cache_read" },
            ]}
          />
          <EfficiencyList
            totalTok={totalTok}
            nonCachedIn={agg.inp + agg.cw}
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
        </div>
      </section>

      <section className="band">
        <div className="split-3">
          <RankBarList
            title="推理强度"
            accentVar={PLATFORM_META.codex.cssVar}
            items={agg.effRows.map((r) => ({
              key: r.name,
              label: r.name,
              tip: (
                <TipCard
                  title={r.name}
                  accent={PLATFORM_META.codex.cssVar}
                  rows={[
                    { label: "Token", value: fmtTok(r.tok) },
                    { label: "API 等价费用", value: fmtUSD(r.cost) },
                    { label: "API 请求", value: `${fmtInt(r.n)} 次` },
                  ]}
                />
              ),
              value: r.tok,
              right: <strong>{fmtTok(r.tok)}</strong>,
            }))}
          />

          <RankBarList
            title="入口来源"
            accentVar={PLATFORM_META.codex.cssVar}
            items={agg.entryRows.map((r) => ({
              key: r.name,
              label: r.name,
              value: r.cnt,
              right: fmtInt(r.cnt),
            }))}
          />

          <KvMetricList
            title="运行事件"
            rows={[
              { label: "长上下文 (>272K)", val: fmtInt(agg.evLongCtx) },
              { label: "上下文压缩", val: fmtInt(agg.compactions) },
              {
                label: "自动审查",
                val: fmtInt(agg.autoReview),
                tip: "计入 Token，费用按 $0 计算",
              },
              { label: "回合中止", val: fmtInt(agg.aborts) },
            ]}
          />
        </div>
      </section>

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
            <th className="text-left">入口</th>
            <th className="text-left">主模型</th>
            <th>提问</th>
            <th>请求</th>
            <th>工具</th>
            <th>时长</th>
            <th>Token</th>
            <th>费用</th>
          </>
        }
        renderRow={(s) => {
          const proj = D.projects[s.proj_idx] || "未记录项目";
          const ent = D.entries[s.entry_idx] || "其他";
          const model = s.top_model_idx >= 0 ? D.models[s.top_model_idx] : "—";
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
              <td className="text-left">
                <span className="tag">{ent}</span>
              </td>
              <td className="text-left num text-ink2">{model}</td>
              <td className="num text-ink2">{fmtInt(s.prompts)}</td>
              <td className="num text-ink2">{fmtInt(s.reqs)}</td>
              <td className="num text-ink2">{fmtInt(s.tools)}</td>
              <td className="num text-ink2">{fmtDurationShort(s.active_min)}</td>
              <td className="num">
                <strong>{fmtTok(s.in + s.cr + s.cw + s.out)}</strong>
              </td>
              <td className="num">{fmtUSD(s.cost)}</td>
            </tr>
          );
        }}
      />
    </div>
  );
}
