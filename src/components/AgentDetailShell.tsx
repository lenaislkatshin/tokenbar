import { ReactNode, useMemo, useState } from "react";
import { BaseSessionRow, PlatformId, RangeKey } from "../types";
import {
  AxisScaleMode,
  fmtDuration,
  fmtDurationAxis,
  fmtInt,
  fmtTok,
  fmtTokAxis,
  fmtUSD,
  fmtUSDAxis,
  shortProject,
} from "../utils/format";
import {
  AgentSummaryRibbon,
  DetailRangeId,
  ModelRankItem,
  ModelRankPane,
  SessionLengthChart,
  toSummaryRange,
  TrendGrain,
  trendTitleOf,
} from "./AgentAnalytics";
import { CalendarHeatmap } from "./CalendarHeatmap";
import { SegOption, SegmentedControl } from "./SegmentedControl";
import { ChartBin, ChartSeriesDef, StackedBarChart } from "./StackedBarChart";
import { WeekdayHourMatrix } from "./WeekdayHourMatrix";
import { TipCard, useTip } from "./Tooltip";

export type AgentMetricId = "tokens" | "cost" | "reqs" | "prompts" | "active";
export type AgentSessSort = "tokens" | "cost" | "recent" | "reqs" | "active";

const DEFAULT_SESSION_LIMIT = 80;

/** 平台专项页统一会话范围筛选、关键词过滤与排序 */
export function filterAndSortSessions<T extends BaseSessionRow>(
  sessions: T[],
  projects: string[],
  params: {
    range: DetailRangeId;
    activeSessSet: Set<number>;
    search: string;
    sort: AgentSessSort;
    tokensOf: (s: T) => number;
    reqsOf: (s: T) => number;
  }
): T[] {
  const q = params.search.trim().toLowerCase();
  return sessions
    .filter((s, idx) => {
      if (params.range !== "all" && !params.activeSessSet.has(idx)) return false;
      if (!q) return true;
      const proj = (projects[s.proj_idx] || "").toLowerCase();
      return proj.includes(q) || s.title.toLowerCase().includes(q);
    })
    .sort((a, b) => {
      if (params.sort === "tokens") return params.tokensOf(b) - params.tokensOf(a);
      if (params.sort === "recent") {
        return b.day_idx - a.day_idx || b.hour - a.hour || b.minute - a.minute;
      }
      if (params.sort === "reqs") return params.reqsOf(b) - params.reqsOf(a);
      if (params.sort === "active") return b.active_min - a.active_min;
      return b.cost - a.cost;
    });
}

/** 平台专项页统一筛选与排序状态 Hook */
export function useAgentDetailState<TTokMode extends string>(
  dayCount: number,
  defaultTokMode: TTokMode
) {
  const [range, setRange] = useState<DetailRangeId>("all");
  const [metric, setMetric] = useState<AgentMetricId>("tokens");
  const [tokMode, setTokMode] = useState<TTokMode>(defaultTokMode);
  const [grain, setGrain] = useState<TrendGrain>("daily");
  const [sessSearch, setSessSearch] = useState("");
  const [sessSort, setSessSort] = useState<AgentSessSort>("tokens");

  const minDay = useMemo(() => {
    if (range === "all") return 0;
    return Math.max(0, dayCount - Number(range));
  }, [range, dayCount]);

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
      ? fmtUSDAxis(v)
      : metric === "tokens"
        ? fmtTokAxis(v)
        : metric === "active"
          ? fmtDurationAxis(v)
          : fmtInt(v);

  const axisMode: AxisScaleMode =
    metric === "active"
      ? "duration"
      : metric === "reqs" || metric === "prompts"
        ? "integer"
        : "number";

  const modelRankBy: "tokens" | "cost" | "reqs" =
    metric === "cost" ? "cost" : metric === "reqs" ? "reqs" : "tokens";

  return {
    range,
    setRange,
    metric,
    setMetric,
    tokMode,
    setTokMode,
    grain,
    setGrain,
    sessSearch,
    setSessSearch,
    sessSort,
    setSessSort,
    minDay,
    formatMetric,
    formatAxis,
    axisMode,
    modelRankBy,
  };
}

/** 平台专项页顶部吸顶筛选栏 */
export function AgentFilterBar<TTokMode extends string>({
  accentVar,
  range,
  onRangeChange,
  metric,
  onMetricChange,
  tokMode,
  onTokModeChange,
  tokModeOptions,
}: {
  accentVar: string;
  range: DetailRangeId;
  onRangeChange: (r: DetailRangeId) => void;
  metric: AgentMetricId;
  onMetricChange: (m: AgentMetricId) => void;
  tokMode: TTokMode;
  onTokModeChange: (t: TTokMode) => void;
  tokModeOptions: SegOption<TTokMode>[];
}) {
  return (
    <div className="filter-bar">
      <div className="filter-group">
        <SegmentedControl<DetailRangeId>
          variant="tabs"
          accentColor={accentVar}
          value={range}
          onChange={onRangeChange}
          options={[
            { value: "all", label: "全部" },
            { value: "90", label: "90 天" },
            { value: "30", label: "30 天" },
            { value: "7", label: "7 天" },
            { value: "1", label: "今日" },
          ]}
        />
        <span className="filter-sep" />
        <SegmentedControl<AgentMetricId>
          variant="tabs"
          accentColor={accentVar}
          value={metric}
          onChange={onMetricChange}
          options={[
            { value: "tokens", label: "Token" },
            { value: "cost", label: "费用" },
            { value: "reqs", label: "请求" },
            { value: "prompts", label: "提问" },
            { value: "active", label: "时长" },
          ]}
        />
        {metric === "tokens" && (
          <>
            <span className="filter-sep" />
            <SegmentedControl<TTokMode>
              variant="tabs"
              accentColor={accentVar}
              value={tokMode}
              onChange={onTokModeChange}
              options={tokModeOptions}
            />
          </>
        )}
      </div>
    </div>
  );
}

export interface RankBarItem {
  key: string;
  label: ReactNode;
  value: number;
  right: ReactNode;
  tip?: ReactNode;
}

/** 通用单色刻线排行面板（项目、工具、思考强度、入口来源、运行模式、推理通道统一复用） */
export function RankBarList({
  title,
  meta,
  items,
  accentVar,
  emptyText = "当前范围暂无记录",
}: {
  title: string;
  meta?: ReactNode;
  items: RankBarItem[];
  accentVar: string;
  emptyText?: string;
}) {
  const tip = useTip();
  const maxVal = Math.max(1, ...items.map((i) => i.value));
  return (
    <div className="pane">
      <div className="band-head">
        <h2 className="band-title">{title}</h2>
        {meta !== undefined && <span className="band-meta num">{meta}</span>}
      </div>
      {items.length === 0 ? (
        <div className="empty-note">{emptyText}</div>
      ) : (
        <div className="rank-list">
          {items.map((item) => (
            <div className="rank-item" key={item.key} {...tip.bind(item.tip)}>
              <div className="rank-top">
                <span className="rank-name">{item.label}</span>
                <span className="num rank-val">{item.right}</span>
              </div>
              <div className="hair-track">
                <div
                  className="hair-fill"
                  style={{
                    width: `${item.value > 0 ? Math.max(0.8, (item.value / maxVal) * 100) : 0}%`,
                    background: accentVar,
                  }}
                />
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

/** 通用细线键值事件面板 */
export function KvMetricList({
  title,
  rows,
}: {
  title: string;
  rows: { label: string; val: ReactNode; tip?: ReactNode }[];
}) {
  const tip = useTip();
  return (
    <div className="pane">
      <div className="band-head">
        <h2 className="band-title">{title}</h2>
      </div>
      <div className="kv-list">
        {rows.map((ev) => (
          <div className="kv-row" key={ev.label} {...tip.bind(ev.tip)}>
            <span className="kv-label">{ev.label}</span>
            <strong className="kv-val num">{ev.val}</strong>
          </div>
        ))}
      </div>
    </div>
  );
}

export interface AgentProjectRow {
  name: string;
  tok: number;
  cost: number;
  reqs: number;
}

export interface AgentToolRow {
  name: string;
  cat: string;
  cnt: number;
}

/** 各平台完全一致的前五个标准分析区块（摘要条、趋势+模型排名、活动日历、习惯矩阵+轮次分布、项目+工具） */
export function AgentCoreSections({
  platform,
  accentVar,
  firstDay,
  dayCount,
  range,
  minDay,
  grain,
  onGrainChange,
  totalTok,
  activeDays,
  cost,
  reqs,
  sessionsCount,
  prompts,
  activeMin,
  cacheHit,
  totalCr,
  bins,
  trendSeries,
  dailyAll,
  matrix,
  histo,
  modelRankBy,
  modelRankItems,
  projRows,
  toolRows,
  totalTools,
  formatAxis,
  formatMetric,
  axisMode,
  onOpenModels,
}: {
  platform: PlatformId;
  accentVar: string;
  firstDay: string;
  dayCount: number;
  range: DetailRangeId;
  minDay: number;
  grain: TrendGrain;
  onGrainChange: (g: TrendGrain) => void;
  totalTok: number;
  activeDays: number;
  cost: number;
  reqs: number;
  sessionsCount: number;
  prompts: number;
  activeMin: number;
  cacheHit: number;
  totalCr: number;
  bins: ChartBin[];
  trendSeries: ChartSeriesDef[];
  dailyAll: Map<number, number>;
  matrix: number[][];
  histo: { label: string; count: number }[];
  modelRankBy: "tokens" | "cost" | "reqs";
  modelRankItems: ModelRankItem[];
  projRows: AgentProjectRow[];
  toolRows: AgentToolRow[];
  totalTools: number;
  formatAxis: (v: number) => string;
  formatMetric: (v: number) => string;
  axisMode: AxisScaleMode;
  onOpenModels: (r: RangeKey) => void;
}) {
  return (
    <>
      <AgentSummaryRibbon
        platform={platform}
        accentVar={accentVar}
        totalTok={totalTok}
        activeDays={activeDays}
        cost={cost}
        reqs={reqs}
        sessionsCount={sessionsCount}
        prompts={prompts}
        activeMin={activeMin}
        cacheHit={cacheHit}
        totalCr={totalCr}
      />

      <section className="band band-tight">
        <div className="split-main">
          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">{trendTitleOf(grain)}</h2>
              <SegmentedControl<TrendGrain>
                value={grain}
                onChange={onGrainChange}
                options={[
                  { value: "daily", label: "按日" },
                  { value: "weekly", label: "按周" },
                  { value: "monthly", label: "按月" },
                ]}
              />
            </div>
            <StackedBarChart
              bins={bins}
              series={trendSeries}
              formatAxis={formatAxis}
              formatValue={formatMetric}
              axisMode={axisMode}
              height={214}
              viewWidth={580}
              seriesNoun="模型"
              showLegend
            />
          </div>

          <ModelRankPane
            platform={platform}
            rankBy={modelRankBy}
            onOpenFullRank={() => onOpenModels(toSummaryRange(range))}
            models={modelRankItems}
          />
        </div>
      </section>

      <section className="band band-tight">
        <CalendarHeatmap
          firstDay={firstDay}
          dayCount={dayCount}
          dailyValues={dailyAll}
          accentVar={accentVar}
          formatValue={formatMetric}
          minDayIdx={minDay}
        />
      </section>

      <section className="band">
        <div className="split-main">
          <div className="pane">
            <div className="band-head">
              <h2 className="band-title">星期 × 时段</h2>
            </div>
            <WeekdayHourMatrix
              grid={matrix}
              accentVar={accentVar}
              formatValue={formatMetric}
              formatRowTotal={formatAxis}
            />
          </div>

          <SessionLengthChart histo={histo} accentVar={accentVar} />
        </div>
      </section>

      <section className="band">
        <div className="split-2">
          <RankBarList
            title="项目"
            meta={projRows.length}
            accentVar={accentVar}
            items={projRows.slice(0, 10).map((r) => ({
              key: r.name,
              label: shortProject(r.name),
              tip: (
                <TipCard
                  title={r.name}
                  accent={accentVar}
                  rows={[
                    { label: "Token", value: fmtTok(r.tok) },
                    { label: "API 等价费用", value: fmtUSD(r.cost) },
                    { label: "API 请求", value: `${fmtInt(r.reqs)} 次` },
                  ]}
                />
              ),
              value: r.tok,
              right: <strong>{fmtTok(r.tok)}</strong>,
            }))}
          />

          <RankBarList
            title="工具调用"
            meta={fmtInt(totalTools)}
            accentVar={accentVar}
            items={toolRows.slice(0, 10).map((r) => ({
              key: r.name,
              label: (
                <span className="mono" style={{ fontSize: 12.5 }}>
                  {r.name}
                </span>
              ),
              tip: (
                <TipCard
                  title={r.name}
                  accent={accentVar}
                  rows={[
                    { label: "分类", value: r.cat },
                    { label: "调用次数", value: `${fmtInt(r.cnt)} 次` },
                  ]}
                />
              ),
              value: r.cnt,
              right: fmtInt(r.cnt),
            }))}
          />
        </div>
      </section>
    </>
  );
}

/** 统一会话明细区块（含搜索、排序、超限展开与空态提示） */
export function AgentSessionsBand<T>({
  sessions,
  search,
  onSearchChange,
  sort,
  onSortChange,
  headers,
  renderRow,
}: {
  sessions: T[];
  search: string;
  onSearchChange: (s: string) => void;
  sort: AgentSessSort;
  onSortChange: (s: AgentSessSort) => void;
  headers: ReactNode;
  renderRow: (session: T) => ReactNode;
}) {
  const [showAll, setShowAll] = useState(false);
  const shown = showAll ? sessions : sessions.slice(0, DEFAULT_SESSION_LIMIT);
  const hasMore = sessions.length > DEFAULT_SESSION_LIMIT;

  return (
    <section className="band">
      <div className="band-head">
        <div className="inline-row">
          <h2 className="band-title">会话明细（{sessions.length}）</h2>
          {hasMore && (
            <button type="button" className="link-btn" onClick={() => setShowAll((v) => !v)}>
              {showAll ? `收起至前 ${DEFAULT_SESSION_LIMIT} 条` : `展开全部 ${sessions.length} 条`}
            </button>
          )}
        </div>
        <div className="toolbar-row">
          <input
            type="search"
            className="search-input"
            placeholder="筛选项目或会话…"
            value={search}
            onChange={(e) => onSearchChange(e.target.value)}
          />
          <SegmentedControl<AgentSessSort>
            value={sort}
            onChange={onSortChange}
            options={[
              { value: "tokens", label: "Token" },
              { value: "cost", label: "费用" },
              { value: "recent", label: "时间" },
              { value: "reqs", label: "请求" },
              { value: "active", label: "时长" },
            ]}
          />
        </div>
      </div>

      {sessions.length === 0 ? (
        <div className="empty-note">当前范围暂无匹配会话</div>
      ) : (
        <div className="table-wrap">
          <table>
            <thead>
              <tr>{headers}</tr>
            </thead>
            <tbody>{shown.map(renderRow)}</tbody>
          </table>
        </div>
      )}
    </section>
  );
}
