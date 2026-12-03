import { useMemo, useState } from "react";
import { ArrowDown, ArrowUp } from "lucide-react";
import { DashboardSnapshot, PlatformId, RangeKey, SummaryModelRow } from "../types";
import { fmtInt, fmtTok, fmtUSD, PLATFORM_META } from "../utils/format";
import { assignModelColors } from "../components/AgentAnalytics";
import { SegmentedControl } from "../components/SegmentedControl";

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
  | "cost";
type PlatformFilter = "all" | PlatformId;
type RankMetric = "tokens" | "cost" | "n";
type ViewMode = "rank" | "table";

interface ModelsViewProps {
  data: DashboardSnapshot;
  range: RangeKey;
  onRangeChange: (r: RangeKey) => void;
  platform: PlatformFilter;
  onPlatformChange: (p: PlatformFilter) => void;
}

const rowTokens = (r: SummaryModelRow) => r.in + r.cr + r.cw + r.out;
const rowAvgTok = (r: SummaryModelRow) => (r.n > 0 ? rowTokens(r) / r.n : 0);
const rowCacheHit = (r: SummaryModelRow) => {
  const rawIn = r.in + r.cr + r.cw;
  return rawIn > 0 ? (r.cr / rawIn) * 100 : 0;
};

export function ModelsView({
  data,
  range,
  onRangeChange,
  platform,
  onPlatformChange,
}: ModelsViewProps) {
  const [search, setSearch] = useState("");
  const [sortKey, setSortKey] = useState<SortKey>("tokens");
  const [sortDir, setSortDir] = useState<1 | -1>(-1);
  const [rankMetric, setRankMetric] = useState<RankMetric>("tokens");
  const [viewMode, setViewMode] = useState<ViewMode>("rank");

  const S = data.summary;

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    const base = S.models[range] || [];
    return base.filter((r) => {
      if (platform !== "all" && r.platform !== platform) return false;
      if (!q) return true;
      return (
        r.model.toLowerCase().includes(q) ||
        r.platform.toLowerCase().includes(q) ||
        PLATFORM_META[r.platform].name.toLowerCase().includes(q)
      );
    });
  }, [S.models, range, platform, search]);

  const rows = useMemo(() => {
    return [...filtered].sort((a, b) => {
      if (sortKey === "model" || sortKey === "platform") {
        return a[sortKey].localeCompare(b[sortKey]) * sortDir;
      }
      if (sortKey === "tokens") return (rowTokens(a) - rowTokens(b)) * sortDir;
      if (sortKey === "avgTok") return (rowAvgTok(a) - rowAvgTok(b)) * sortDir;
      if (sortKey === "cacheHit") return (rowCacheHit(a) - rowCacheHit(b)) * sortDir;
      return (a[sortKey] - b[sortKey]) * sortDir;
    });
  }, [filtered, sortKey, sortDir]);

  const rankVal = (r: SummaryModelRow) =>
    rankMetric === "cost" ? r.cost : rankMetric === "n" ? r.n : rowTokens(r);

  const rankedRows = useMemo(
    () => [...filtered].sort((a, b) => rankVal(b) - rankVal(a)),
    [filtered, rankMetric]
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
        return acc;
      },
      { n: 0, in: 0, cr: 0, cw: 0, out: 0, tok: 0, cost: 0 }
    );
  }, [rows]);

  const rankSum = Math.max(
    1e-9,
    rankMetric === "cost" ? totals.cost : rankMetric === "n" ? totals.n : totals.tok
  );
  const maxRank = Math.max(1e-9, ...rankedRows.map(rankVal));
  const totalRawIn = totals.in + totals.cr + totals.cw;
  const totalCacheHit = totalRawIn > 0 ? (totals.cr / totalRawIn) * 100 : 0;

  const toggleSort = (k: SortKey) => {
    if (sortKey === k) setSortDir((d) => (d === 1 ? -1 : 1));
    else {
      setSortKey(k);
      setSortDir(k === "model" || k === "platform" ? 1 : -1);
    }
  };

  const renderTh = (k: SortKey, label: string, align?: "left" | "right") => {
    const active = sortKey === k;
    return (
      <th
        className={`sortable ${active ? "sorted" : ""}`}
        style={align ? { textAlign: align } : undefined}
        onClick={() => toggleSort(k)}
      >
        <span style={{ display: "inline-flex", alignItems: "center", gap: 3 }}>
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
            value={range}
            onChange={onRangeChange}
            options={[
              { value: "all", label: "全部" },
              { value: "d90", label: "90 天" },
              { value: "d30", label: "30 天" },
              { value: "week", label: "7 天" },
              { value: "cur_week", label: "本周期" },
              { value: "today", label: "今日" },
            ]}
          />
          <SegmentedControl<PlatformFilter>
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
        <input
          type="search"
          className="search-input"
          placeholder="筛选模型或平台…"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
        />
      </div>

      {/* 模型账单（条状排名 / 详细账表切换，消除上下重复） */}
      <section className="band">
        <div className="band-head">
          <div style={{ display: "inline-flex", alignItems: "baseline", gap: 10 }}>
            <h2 className="band-title">模型账单（{rows.length}）</h2>
            <span className="band-meta num">
              合计 {fmtTok(totals.tok)} · {fmtUSD(totals.cost)}
            </span>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {viewMode === "rank" && (
              <SegmentedControl<RankMetric>
                value={rankMetric}
                onChange={setRankMetric}
                options={[
                  { value: "tokens", label: "按 Token" },
                  { value: "cost", label: "按费用" },
                  { value: "n", label: "按请求" },
                ]}
              />
            )}
            <SegmentedControl<ViewMode>
              value={viewMode}
              onChange={setViewMode}
              options={[
                { value: "rank", label: "条状排名" },
                { value: "table", label: "详细账表" },
              ]}
            />
          </div>
        </div>

        {viewMode === "rank" ? (
          rankedRows.length === 0 ? (
            <div style={{ color: "var(--muted)", fontSize: 12.5 }}>暂无匹配模型</div>
          ) : (
            <div className="rank-list">
              {rankedRows.map((r, idx) => {
                const pm = PLATFORM_META[r.platform];
                const mColor = modelColorMap.get(`${r.platform}-${r.model}`) || pm.cssVar;
                const tok = rowTokens(r);
                const val = rankVal(r);
                const share = (val / rankSum) * 100;
                const primaryStr =
                  rankMetric === "cost"
                    ? fmtUSD(r.cost)
                    : rankMetric === "n"
                      ? `${fmtInt(r.n)} 次`
                      : fmtTok(tok);
                const secondaryStr =
                  rankMetric === "cost"
                    ? `${fmtTok(tok)} · ${fmtInt(r.n)} 次`
                    : rankMetric === "n"
                      ? `${fmtTok(tok)} · ${fmtUSD(r.cost)}`
                      : `${fmtUSD(r.cost)} · ${fmtInt(r.n)} 次`;
                return (
                  <div className="rank-item" key={`${r.platform}-${r.model}`}>
                    <div className="rank-top">
                      <span className="rank-name">
                        <span className="num" style={{ color: "var(--muted)", fontSize: 11, width: 18 }}>
                          {String(idx + 1).padStart(2, "0")}
                        </span>
                        <span className="swatch-bar" style={{ background: mColor, height: 10 }} />
                        <span style={{ fontWeight: 500 }}>{r.model}</span>
                        <span style={{ color: "var(--muted)", fontSize: 11 }}>{pm.navName}</span>
                      </span>
                      <span className="num" style={{ display: "inline-flex", alignItems: "baseline", gap: 10, flexShrink: 0 }}>
                        <strong style={{ fontWeight: 600 }}>{primaryStr}</strong>
                        <span style={{ color: "var(--muted)", fontSize: 11, width: 44, textAlign: "right" }}>
                          {share >= 0.1 ? `${share.toFixed(1)}%` : "<0.1%"}
                        </span>
                        <span style={{ color: "var(--muted)", fontSize: 11, minWidth: 120, textAlign: "right" }}>
                          {secondaryStr}
                        </span>
                      </span>
                    </div>
                    <div className="hair-track" style={{ height: 5 }}>
                      <div
                        className="hair-fill"
                        style={{ width: `${Math.max(1, (val / maxRank) * 100)}%`, background: mColor }}
                      />
                    </div>
                  </div>
                );
              })}
            </div>
          )
        ) : (
          <div className="table-wrap">
          <table>
            <thead>
              <tr>
                {renderTh("platform", "平台", "left")}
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
                {renderTh("cost", "费用")}
              </tr>
            </thead>
            <tbody>
              {rows.map((r: SummaryModelRow) => {
                const pm = PLATFORM_META[r.platform];
                const mColor = modelColorMap.get(`${r.platform}-${r.model}`) || pm.cssVar;
                const tok = rowTokens(r);
                const share = totals.tok > 0 ? (tok / totals.tok) * 100 : 0;
                return (
                  <tr key={`${r.platform}-${r.model}`}>
                    <td>
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
                        <span className="swatch-bar" style={{ background: pm.cssVar, height: 10 }} />
                        {pm.navName}
                      </span>
                    </td>
                    <td style={{ textAlign: "left", fontWeight: 500 }}>
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
                        <span className="swatch-bar" style={{ background: mColor, height: 10 }} />
                        {r.model}
                      </span>
                    </td>
                    <td className="num">
                      <strong style={{ fontWeight: 600 }}>{fmtTok(tok)}</strong>
                      <span style={{ color: "var(--muted)", marginLeft: 8, fontSize: 11, display: "inline-block", width: 44, textAlign: "right" }}>
                        {share.toFixed(1)}%
                      </span>
                    </td>
                    <td className="num">{fmtInt(r.sessions)}</td>
                    <td className="num">{fmtInt(r.n)}</td>
                    <td className="num" style={{ color: "var(--ink-2)" }}>{fmtTok(rowAvgTok(r))}</td>
                    <td className="num" style={{ color: "var(--ink-2)" }}>{rowCacheHit(r).toFixed(1)}%</td>
                    <td className="num">{fmtTok(r.in)}</td>
                    <td className="num">{fmtTok(r.cr)}</td>
                    <td className="num">{fmtTok(r.cw)}</td>
                    <td className="num">{fmtTok(r.out)}</td>
                    <td className="num" style={{ color: "var(--ink-2)" }}>
                      {fmtUSD(r.cost)}
                    </td>
                  </tr>
                );
              })}
            </tbody>
            <tfoot>
              <tr>
                <td colSpan={2}>合计</td>
                <td className="num">{fmtTok(totals.tok)}</td>
                <td className="num">—</td>
                <td className="num">{fmtInt(totals.n)}</td>
                <td className="num">{fmtTok(totals.n ? totals.tok / totals.n : 0)}</td>
                <td className="num">{totalCacheHit.toFixed(1)}%</td>
                <td className="num">{fmtTok(totals.in)}</td>
                <td className="num">{fmtTok(totals.cr)}</td>
                <td className="num">{fmtTok(totals.cw)}</td>
                <td className="num">{fmtTok(totals.out)}</td>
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
