import { useCallback, useMemo, useState } from "react";
import { ArrowDown, ArrowUp } from "lucide-react";
import { DashboardSnapshot, PlatformFilter, RangeKey, SummaryModelRow } from "../types";
import {
  calcTps,
  compareNullableNum,
  fmtInt,
  fmtLatency,
  fmtPct,
  fmtTok,
  fmtTps,
  fmtUSD,
  PLATFORM_META,
  resolveEnabledPlatforms,
} from "../utils/format";
import { assignModelColors } from "../components/AgentAnalytics";
import { SegmentedControl } from "../components/SegmentedControl";
import { buildPlatformFilterOptions, ModelLogo, PlatformLogo } from "../components/PlatformLogo";
import { TipCard, TipRowItem, useTip } from "../components/Tooltip";

type SortKey =
  | "platform"
  | "model"
  | "tokens"
  | "sessions"
  | "n"
  | "avgTok"
  | "cacheHit"
  | "in"
  | "cr"
  | "cw"
  | "out"
  | "tps"
  | "decTps"
  | "ttft"
  | "cost";
type RankMetric = "tokens" | "cost" | "n" | "tps";
export type ModelsViewMode = "rank" | "table";

interface ModelsViewProps {
  data: DashboardSnapshot;
  range: RangeKey;
  onRangeChange: (r: RangeKey) => void;
  platform: PlatformFilter;
  onPlatformChange: (p: PlatformFilter) => void;
  viewMode: ModelsViewMode;
  onViewModeChange: (m: ModelsViewMode) => void;
}

const rowTokens = (r: SummaryModelRow) => r.in + r.cr + r.cw + r.out;
const rowAvgTok = (r: SummaryModelRow) => (r.n > 0 ? rowTokens(r) / r.n : 0);
const rowCacheHit = (r: SummaryModelRow) => {
  const rawIn = r.in + r.cr + r.cw;
  return rawIn > 0 ? (r.cr / rawIn) * 100 : 0;
};
const rowTps = (r: SummaryModelRow) => calcTps(r.tps_out, r.tps_ms);
const rowDecTps = (r: SummaryModelRow) => calcTps(r.dec_out, r.dec_ms);
const rowTtft = (r: SummaryModelRow) => (r.ttft_n > 0 ? r.ttft_ms / r.ttft_n : null);
const rowSpeedTipRows = (r: SummaryModelRow): TipRowItem[] => {
  const e2e = rowTps(r);
  const dec = rowDecTps(r);
  const ttft = rowTtft(r);
  if (e2e === null && dec === null) return [];
  const rows: TipRowItem[] = [];
  if (e2e !== null) rows.push({ label: "端到端速度", value: fmtTps(e2e) });
  if (dec !== null) rows.push({ label: "纯解码速度", value: fmtTps(dec) });
  if (ttft !== null) rows.push({ label: "平均 TTFT", value: fmtLatency(ttft) });
  return rows;
};

export function ModelsView({
  data,
  range,
  onRangeChange,
  platform,
  onPlatformChange,
  viewMode,
  onViewModeChange,
}: ModelsViewProps) {
  const [search, setSearch] = useState("");
  const [sortKey, setSortKey] = useState<SortKey>("tokens");
  const [sortDir, setSortDir] = useState<1 | -1>(-1);
  const [rankMetric, setRankMetric] = useState<RankMetric>("tokens");

  const S = data.summary;
  const enabledPlatforms = useMemo(
    () => resolveEnabledPlatforms(data.preferences.enabled_platforms),
    [data.preferences.enabled_platforms]
  );
  const enabledSet = useMemo(() => new Set(enabledPlatforms), [enabledPlatforms]);
  const effectivePlatform: PlatformFilter =
    platform === "all" || enabledSet.has(platform) ? platform : "all";
  const singleActivePlat =
    effectivePlatform !== "all"
      ? effectivePlatform
      : enabledPlatforms.length === 1
        ? enabledPlatforms[0]
        : null;
  const showPlatformCol = effectivePlatform === "all" && enabledPlatforms.length > 1;
  const showDecodeCols =
    singleActivePlat === "antigravity" ||
    singleActivePlat === "dsh" ||
    singleActivePlat === "grok" ||
    singleActivePlat === "kimi" ||
    singleActivePlat === "minimax";

  // 切离支持解码/TTFT 列的平台后，自动回落排序键，避免按隐藏列排序
  const effectiveSortKey: SortKey =
    !showDecodeCols && (sortKey === "decTps" || sortKey === "ttft")
      ? "tokens"
      : !showPlatformCol && sortKey === "platform"
        ? "tokens"
        : sortKey;

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    const base = S.models[range] || [];
    return base.filter((r) => {
      if (!enabledSet.has(r.platform)) return false;
      if (effectivePlatform !== "all" && r.platform !== effectivePlatform) return false;
      if (!q) return true;
      return (
        r.model.toLowerCase().includes(q) ||
        r.platform.toLowerCase().includes(q) ||
        PLATFORM_META[r.platform].name.toLowerCase().includes(q) ||
        PLATFORM_META[r.platform].short.toLowerCase().includes(q)
      );
    });
  }, [S.models, range, enabledSet, effectivePlatform, search]);

  const rows = useMemo(() => {
    return [...filtered].sort((a, b) => {
      if (effectiveSortKey === "model" || effectiveSortKey === "platform") {
        return a[effectiveSortKey].localeCompare(b[effectiveSortKey]) * sortDir;
      }
      if (effectiveSortKey === "tokens") return (rowTokens(a) - rowTokens(b)) * sortDir;
      if (effectiveSortKey === "avgTok") return (rowAvgTok(a) - rowAvgTok(b)) * sortDir;
      if (effectiveSortKey === "cacheHit") return (rowCacheHit(a) - rowCacheHit(b)) * sortDir;
      if (effectiveSortKey === "tps") return compareNullableNum(rowTps(a), rowTps(b), sortDir);
      if (effectiveSortKey === "decTps") {
        return compareNullableNum(rowDecTps(a), rowDecTps(b), sortDir);
      }
      if (effectiveSortKey === "ttft") return compareNullableNum(rowTtft(a), rowTtft(b), sortDir);
      return (a[effectiveSortKey] - b[effectiveSortKey]) * sortDir;
    });
  }, [filtered, effectiveSortKey, sortDir]);

  const rankVal = useCallback(
    (r: SummaryModelRow) =>
      rankMetric === "cost"
        ? r.cost
        : rankMetric === "n"
          ? r.n
          : rankMetric === "tps"
            ? (rowTps(r) ?? 0)
            : rowTokens(r),
    [rankMetric]
  );

  const rankedRows = useMemo(
    () => [...filtered].sort((a, b) => rankVal(b) - rankVal(a)),
    [filtered, rankVal]
  );

  const modelColorMap = useMemo(() => {
    return assignModelColors(
      rankedRows.map((r) => ({
        key: `${r.platform}-${r.model}`,
        label: r.model,
        modelName: r.model,
        platform: r.platform,
      })),
      "antigravity"
    ).colorMap;
  }, [rankedRows]);

  const totals = useMemo(() => {
    return rows.reduce(
      (acc, r) => {
        acc.n += r.n;
        acc.in += r.in;
        acc.cr += r.cr;
        acc.cw += r.cw;
        acc.out += r.out;
        acc.tok += rowTokens(r);
        acc.cost += r.cost;
        acc.tpsOut += r.tps_out;
        acc.tpsMs += r.tps_ms;
        acc.decOut += r.dec_out;
        acc.decMs += r.dec_ms;
        acc.ttftMs += r.ttft_ms;
        acc.ttftN += r.ttft_n;
        return acc;
      },
      {
        n: 0,
        in: 0,
        cr: 0,
        cw: 0,
        out: 0,
        tok: 0,
        cost: 0,
        tpsOut: 0,
        tpsMs: 0,
        decOut: 0,
        decMs: 0,
        ttftMs: 0,
        ttftN: 0,
      }
    );
  }, [rows]);

  const rankSum = Math.max(
    1e-9,
    rankMetric === "cost" ? totals.cost : rankMetric === "n" ? totals.n : totals.tok
  );
  const maxRank = Math.max(1e-9, ...rankedRows.map(rankVal));
  const totalRawIn = totals.in + totals.cr + totals.cw;
  const totalCacheHit = totalRawIn > 0 ? (totals.cr / totalRawIn) * 100 : 0;
  const totalTps = calcTps(totals.tpsOut, totals.tpsMs);
  const totalDecTps = calcTps(totals.decOut, totals.decMs);
  const totalTtft = totals.ttftN > 0 ? totals.ttftMs / totals.ttftN : null;
  const platformOptions = useMemo(
    () => buildPlatformFilterOptions(enabledPlatforms),
    [enabledPlatforms]
  );

  const toggleSort = (k: SortKey) => {
    if (effectiveSortKey === k) {
      setSortDir((d) => (d === 1 ? -1 : 1));
    } else {
      setSortKey(k);
      setSortDir(k === "model" || k === "platform" || k === "ttft" ? 1 : -1);
    }
  };

  const tip = useTip();
  const renderTh = (k: SortKey, label: string, align?: "left" | "right", hint?: string) => {
    const active = effectiveSortKey === k;
    return (
      <th
        className={`sortable ${active ? "sorted" : ""} ${align === "left" ? "text-left" : ""}`}
        {...tip.bind(hint)}
        onClick={() => toggleSort(k)}
      >
        <span className="inline-row-sm" style={{ gap: 3 }}>
          {label}
          {active && (sortDir === -1 ? <ArrowDown size={11} /> : <ArrowUp size={11} />)}
        </span>
      </th>
    );
  };

  return (
    <div className="sheet">
      <div className="filter-bar">
        <div className="filter-group">
          <SegmentedControl<RangeKey>
            ariaLabel="时间范围"
            variant="tabs"
            value={range}
            onChange={onRangeChange}
            options={[
              { value: "all", label: "全部" },
              { value: "d90", label: "90 天" },
              { value: "d30", label: "30 天" },
              { value: "week", label: "7 天" },
              { value: "today", label: "今日" },
            ]}
          />
          {enabledPlatforms.length > 1 && (
            <>
              <span className="filter-sep" />
              <SegmentedControl<PlatformFilter>
                ariaLabel="平台筛选"
                variant="tabs"
                value={effectivePlatform}
                onChange={onPlatformChange}
                options={platformOptions}
              />
            </>
          )}
        </div>
        <input
          type="search"
          className="search-input"
          placeholder="筛选模型或平台…"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
        />
      </div>

      <section className="band">
        <div className="band-head">
          <h2 className="band-title">模型账单（{rows.length}）</h2>
          <div className="toolbar-row" style={{ gap: 6 }}>
            {viewMode === "rank" && (
              <>
                <SegmentedControl<RankMetric>
                  value={rankMetric}
                  onChange={setRankMetric}
                  options={[
                    { value: "tokens", label: "Token" },
                    { value: "cost", label: "费用" },
                    { value: "n", label: "请求" },
                    { value: "tps", label: "速度" },
                  ]}
                />
                <span className="seg-sep" />
              </>
            )}
            <SegmentedControl<ModelsViewMode>
              value={viewMode}
              onChange={onViewModeChange}
              options={[
                { value: "rank", label: "条状排名" },
                { value: "table", label: "详细账表" },
              ]}
            />
          </div>
        </div>

        {viewMode === "rank" ? (
          rankedRows.length === 0 ? (
            <div className="empty-note">暂无匹配模型</div>
          ) : (
            <div className="rank-list">
              {rankedRows.map((r, idx) => {
                const pm = PLATFORM_META[r.platform];
                const mColor = modelColorMap.get(`${r.platform}-${r.model}`) || pm.cssVar;
                const tok = rowTokens(r);
                const tps = rowTps(r);
                const val = rankVal(r);
                const share = (val / rankSum) * 100;
                const primaryStr =
                  rankMetric === "cost"
                    ? fmtUSD(r.cost)
                    : rankMetric === "n"
                      ? `${fmtInt(r.n)} 次`
                      : rankMetric === "tps"
                        ? fmtTps(tps)
                        : fmtTok(tok);
                const speedRows = rowSpeedTipRows(r);
                const rankTip = (
                  <TipCard
                    title={r.model}
                    accent={mColor}
                    badge={pm.navName}
                    rows={[
                      { label: "Token", value: fmtTok(tok) },
                      { label: "API 等价费用", value: fmtUSD(r.cost) },
                      { label: "API 请求", value: `${fmtInt(r.n)} 次` },
                      ...speedRows,
                    ]}
                  />
                );
                return (
                  <div
                    className="rank-item"
                    key={`${r.platform}-${r.model}`}
                    {...tip.bind(rankTip)}
                  >
                    <div className="rank-top">
                      <span className="rank-name">
                        <span className="num text-data-muted" style={{ fontSize: 11, width: 20 }}>
                          {String(idx + 1).padStart(2, "0")}
                        </span>
                        <ModelLogo model={r.model} platform={r.platform} size={13} color={mColor} />
                        <span style={{ fontWeight: 500 }}>{r.model}</span>
                      </span>
                      <span className="num rank-val-group">
                        <strong style={{ fontWeight: 600 }}>{primaryStr}</strong>
                        {rankMetric !== "tps" && (
                          <span className="rank-share">{fmtPct(share)}</span>
                        )}
                      </span>
                    </div>
                    <div className="hair-track hair-track-lg">
                      <div
                        className="hair-fill"
                        style={{
                          width: `${val > 0 ? Math.max(1, (val / maxRank) * 100) : 0}%`,
                          background: mColor,
                        }}
                      />
                    </div>
                  </div>
                );
              })}
            </div>
          )
        ) : rows.length === 0 ? (
          <div className="empty-note">暂无匹配模型</div>
        ) : (
          <div className="table-wrap">
            <table className="table-dense">
              <thead>
                <tr>
                  {showPlatformCol && renderTh("platform", "平台", "left")}
                  {renderTh("model", "模型", "left")}
                  {renderTh("tokens", "总 Token")}
                  {renderTh("sessions", "会话")}
                  {renderTh("n", "请求")}
                  {renderTh("avgTok", "均次 Token")}
                  {renderTh("cacheHit", "缓存命中")}
                  {renderTh("in", "输入")}
                  {renderTh("cr", "缓存读")}
                  {renderTh("cw", "缓存写")}
                  {renderTh("out", "输出")}
                  {renderTh(
                    "tps",
                    showDecodeCols ? "端到端" : "tok/s",
                    undefined,
                    "端到端输出速度（输出 Token ÷ 请求耗时，含首字延迟与思考，不含工具执行）"
                  )}
                  {showDecodeCols &&
                    renderTh(
                      "decTps",
                      "纯解码",
                      undefined,
                      "纯流式解码速度（首 Token 至末 Token）"
                    )}
                  {showDecodeCols &&
                    renderTh("ttft", "TTFT", undefined, "平均首字延迟（Time To First Token）")}
                  {renderTh("cost", "费用")}
                </tr>
              </thead>
              <tbody>
                {rows.map((r: SummaryModelRow) => {
                  const pm = PLATFORM_META[r.platform];
                  const mColor = modelColorMap.get(`${r.platform}-${r.model}`) || pm.cssVar;
                  const tok = rowTokens(r);
                  const share = totals.tok > 0 ? (tok / totals.tok) * 100 : 0;
                  const tps = rowTps(r);
                  const decTps = rowDecTps(r);
                  const ttft = rowTtft(r);
                  return (
                    <tr key={`${r.platform}-${r.model}`}>
                      {showPlatformCol && (
                        <td className="text-ink2">
                          <span className="inline-row">
                            <PlatformLogo platform={r.platform} size={13} />
                            {pm.navName}
                          </span>
                        </td>
                      )}
                      <td className="text-left" style={{ fontWeight: 500 }}>
                        <span className="inline-row">
                          <ModelLogo
                            model={r.model}
                            platform={r.platform}
                            size={13}
                            color={mColor}
                          />
                          {r.model}
                        </span>
                      </td>
                      <td
                        className="num"
                        {...tip.bind(
                          <TipCard
                            rows={[{ label: "占总 Token", value: `${share.toFixed(1)}%` }]}
                          />
                        )}
                      >
                        <strong style={{ fontWeight: 600 }}>{fmtTok(tok)}</strong>
                      </td>
                      <td className="num text-ink2">{fmtInt(r.sessions)}</td>
                      <td className="num text-ink2">{fmtInt(r.n)}</td>
                      <td className="num text-ink2">{fmtTok(rowAvgTok(r))}</td>
                      <td className="num text-ink2">{rowCacheHit(r).toFixed(1)}%</td>
                      <td className="num text-ink2">{fmtTok(r.in)}</td>
                      <td className="num text-ink2">{fmtTok(r.cr)}</td>
                      <td className="num text-ink2">{fmtTok(r.cw)}</td>
                      <td className="num text-ink2">{fmtTok(r.out)}</td>
                      <td
                        className={`num ${tps !== null ? "text-ink2" : "text-muted"}`}
                        {...tip.bind(
                          rowSpeedTipRows(r).length > 0 ? (
                            <TipCard rows={rowSpeedTipRows(r)} />
                          ) : undefined
                        )}
                      >
                        {fmtTps(tps, showDecodeCols ? "short" : "none")}
                      </td>
                      {showDecodeCols && (
                        <td className={`num ${decTps !== null ? "text-ink2" : "text-muted"}`}>
                          {fmtTps(decTps, "short")}
                        </td>
                      )}
                      {showDecodeCols && (
                        <td className={`num ${ttft !== null ? "text-ink2" : "text-muted"}`}>
                          {fmtLatency(ttft)}
                        </td>
                      )}
                      <td className="num">{fmtUSD(r.cost)}</td>
                    </tr>
                  );
                })}
              </tbody>
              <tfoot>
                <tr>
                  <td colSpan={showPlatformCol ? 2 : 1}>合计</td>
                  <td className="num">{fmtTok(totals.tok)}</td>
                  <td className="num">—</td>
                  <td className="num">{fmtInt(totals.n)}</td>
                  <td className="num">{fmtTok(totals.n ? totals.tok / totals.n : 0)}</td>
                  <td className="num">{totalCacheHit.toFixed(1)}%</td>
                  <td className="num">{fmtTok(totals.in)}</td>
                  <td className="num">{fmtTok(totals.cr)}</td>
                  <td className="num">{fmtTok(totals.cw)}</td>
                  <td className="num">{fmtTok(totals.out)}</td>
                  <td className="num">{fmtTps(totalTps, showDecodeCols ? "short" : "none")}</td>
                  {showDecodeCols && <td className="num">{fmtTps(totalDecTps, "short")}</td>}
                  {showDecodeCols && <td className="num">{fmtLatency(totalTtft)}</td>}
                  <td className="num">{fmtUSD(totals.cost)}</td>
                </tr>
              </tfoot>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}
