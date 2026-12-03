import { useMemo, useState } from "react";
import { ChevronDown, ChevronUp } from "lucide-react";
import { FloatingTooltip, TooltipState } from "./Tooltip";

export interface ChartSeriesDef {
  key: string;
  label: string;
  color: string;
}

export interface ChartBin {
  label: string;
  fullLabel: string;
  values: Record<string, number>;
  total: number;
  extra?: string;
}

interface StackedBarChartProps {
  bins: ChartBin[];
  series: ChartSeriesDef[];
  formatAxis: (v: number) => string;
  formatValue: (v: number) => string;
  height?: number;
  viewWidth?: number;
  maxLegendItems?: number;
  emptyText?: string;
  showLegend?: boolean;
  onSelectBin?: (bin: ChartBin, idx: number) => void;
}

export function StackedBarChart({
  bins,
  series,
  formatAxis,
  formatValue,
  height = 236,
  viewWidth = 900,
  maxLegendItems = 6,
  emptyText = "当前范围暂无记录",
  showLegend = false,
  onSelectBin,
}: StackedBarChartProps) {
  const [hoverIdx, setHoverIdx] = useState(-1);
  const [hoverSeries, setHoverSeries] = useState<string | null>(null);
  const [hoverOverflow, setHoverOverflow] = useState(false);
  const [focusedSeries, setFocusedSeries] = useState<string | null>(null);
  const [legendExpanded, setLegendExpanded] = useState(false);
  const [tip, setTip] = useState<TooltipState | null>(null);

  const activeKey = useMemo(() => {
    if (focusedSeries && series.some((s) => s.key === focusedSeries)) return focusedSeries;
    return null;
  }, [focusedSeries, series]);

  const effectiveSeries = useMemo(
    () => (activeKey ? series.filter((s) => s.key === activeKey) : series),
    [series, activeKey]
  );

  const binTotalOf = (bin: ChartBin) =>
    activeKey ? bin.values[activeKey] || 0 : bin.total;

  const maxV = useMemo(() => {
    const m = bins.reduce(
      (acc, b) => Math.max(acc, activeKey ? b.values[activeKey] || 0 : b.total),
      0
    );
    return m > 0 ? m * 1.06 : 0;
  }, [bins, activeKey]);

  const legendSeries = useMemo(() => {
    if (!showLegend || series.length <= 1) return [];
    const totals = new Map<string, number>();
    for (const b of bins) {
      for (const s of series) {
        totals.set(s.key, (totals.get(s.key) || 0) + (b.values[s.key] || 0));
      }
    }
    return series.filter((s) => (totals.get(s.key) || 0) > 0);
  }, [showLegend, series, bins]);

  // 仅当隐藏项不少于 2 个时才折叠，避免“其他 1”反而多占位置
  const hasOverflow = maxLegendItems > 0 && legendSeries.length > maxLegendItems + 1;
  const overflowLegend = useMemo(
    () => (hasOverflow ? legendSeries.slice(maxLegendItems) : []),
    [hasOverflow, legendSeries, maxLegendItems]
  );
  const overflowKeySet = useMemo(
    () => new Set(overflowLegend.map((s) => s.key)),
    [overflowLegend]
  );

  const visibleLegend = useMemo(() => {
    if (!hasOverflow || legendExpanded) return legendSeries;
    const head = legendSeries.slice(0, maxLegendItems);
    if (activeKey && overflowKeySet.has(activeKey)) {
      const focused = overflowLegend.find((s) => s.key === activeKey);
      if (focused) return [...head, focused];
    }
    return head;
  }, [hasOverflow, legendExpanded, legendSeries, maxLegendItems, activeKey, overflowKeySet, overflowLegend]);

  const renderLegend = () => {
    if (legendSeries.length === 0) return null;
    return (
      <div className="chart-legend" aria-label="图例（点击聚焦单个模型）">
        {visibleLegend.map((s) => {
          const isFocused = activeKey === s.key;
          const isDimmed =
            (activeKey !== null && !isFocused) ||
            (activeKey === null && hoverSeries !== null && hoverSeries !== s.key) ||
            (activeKey === null && hoverSeries === null && hoverOverflow && !overflowKeySet.has(s.key));
          return (
            <button
              key={s.key}
              type="button"
              className={`legend-item ${isFocused ? "focused" : ""} ${isDimmed ? "dimmed" : ""}`}
              onMouseEnter={() => {
                setHoverOverflow(false);
                setHoverSeries(s.key);
              }}
              onMouseLeave={() => setHoverSeries(null)}
              onClick={() => setFocusedSeries((prev) => (prev === s.key ? null : s.key))}
              title={isFocused ? "点击显示全部" : `点击仅看 ${s.label}`}
            >
              <span className="swatch-bar" style={{ background: s.color, height: 9 }} />
              <span>{s.label}</span>
            </button>
          );
        })}

        {hasOverflow && (
          <button
            type="button"
            className={`legend-toggle ${hoverOverflow ? "active" : ""}`}
            onMouseEnter={() => {
              if (!legendExpanded) {
                setHoverSeries(null);
                setHoverOverflow(true);
              }
            }}
            onMouseLeave={() => setHoverOverflow(false)}
            onClick={() => {
              setHoverOverflow(false);
              setLegendExpanded((v) => !v);
            }}
            title={legendExpanded ? "收起其余模型" : `展开其余 ${overflowLegend.length} 个模型`}
          >
            {legendExpanded ? (
              <>
                <span>收起</span>
                <ChevronUp size={11} />
              </>
            ) : (
              <>
                <span className="num">其他 {overflowLegend.length}</span>
                <ChevronDown size={11} />
              </>
            )}
          </button>
        )}
      </div>
    );
  };

  if (!bins.length || maxV <= 0) {
    return (
      <div>
        {renderLegend()}
        <div
          style={{
            height,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            color: "var(--muted)",
            fontSize: 12.5,
            borderTop: "1px dashed var(--line)",
            borderBottom: "1px dashed var(--line)",
          }}
        >
          {emptyText}
        </div>
      </div>
    );
  }

  const viewW = viewWidth;
  const viewH = height;
  const padL = 48;
  const padR = 8;
  const padT = 10;
  const padB = 26;
  const plotW = viewW - padL - padR;
  const plotH = viewH - padT - padB;

  const stepW = plotW / bins.length;
  const barW = Math.max(2, Math.min(24, stepW * 0.6));
  const maxLabels = viewW <= 640 ? 7 : 10;
  const stride = Math.max(1, Math.ceil(bins.length / maxLabels));
  const ticks = [0, 0.333, 0.667, 1];
  const highlightSeriesKey = activeKey || hoverSeries;

  return (
    <div
      style={{ position: "relative", width: "100%" }}
      onMouseLeave={() => {
        setHoverIdx(-1);
        setTip(null);
      }}
    >
      {renderLegend()}

      <svg
        viewBox={`0 0 ${viewW} ${viewH}`}
        style={{ width: "100%", height: "auto", display: "block" }}
      >
        {/* Y 轴刻线 */}
        {ticks.map((r, ti) => {
          const y = padT + plotH * (1 - r);
          return (
            <g key={ti}>
              <line
                x1={padL}
                y1={y}
                x2={viewW - padR}
                y2={y}
                stroke={ti === 0 ? "var(--line-strong)" : "var(--line)"}
                strokeWidth="1"
              />
              <text
                x={padL - 8}
                y={y}
                textAnchor="end"
                dominantBaseline="middle"
                fill="var(--muted)"
                style={{ fontSize: 10.5, fontFamily: "var(--sans)", fontVariantNumeric: "tabular-nums" }}
              >
                {formatAxis(maxV * r)}
              </text>
            </g>
          );
        })}

        {/* 精密垂直十字准星线 */}
        {hoverIdx >= 0 && hoverIdx < bins.length && (
          <line
            x1={padL + stepW * (hoverIdx + 0.5)}
            y1={padT}
            x2={padL + stepW * (hoverIdx + 0.5)}
            y2={padT + plotH}
            stroke="var(--ink)"
            strokeOpacity={0.22}
            strokeDasharray="2 2"
            strokeWidth="1"
          />
        )}

        {/* 柱与底部刻度 */}
        {bins.map((bin, idx) => {
          const cx = padL + stepW * (idx + 0.5);
          const x = cx - barW / 2;
          let curY = padT + plotH;
          const isHover = hoverIdx === idx;
          const dimmed = hoverIdx >= 0 && !isHover;
          const nonZero = effectiveSeries.filter((s) => (bin.values[s.key] || 0) > 0);
          const isLast = idx === bins.length - 1;
          const tooCloseToLast =
            !isLast && stride > 1 && bins.length - 1 - idx < Math.ceil(stride * 0.65);
          const showLabel = isLast || (idx % stride === 0 && !tooCloseToLast);
          const curTotal = binTotalOf(bin);

          const segs = nonZero.map((s) => {
            const val = bin.values[s.key] || 0;
            const rawH = Math.max(1.5, (val / maxV) * plotH);
            const yTop = Math.max(padT, curY - rawH);
            const segH = Math.max(0.5, curY - yTop);
            curY = yTop;
            return { s, yTop, segH };
          });

          // 仅在相邻堆叠段之间留垂直缝隙，避免四边描边把多系列细柱左右变窄
          const segGap = 0.75;
          for (let i = 0; i < segs.length - 1; i++) {
            const lower = segs[i];
            const upper = segs[i + 1];
            if (lower.segH > 2 && upper.segH > 2) {
              lower.yTop += segGap / 2;
              lower.segH -= segGap / 2;
              upper.segH -= segGap / 2;
            } else if (lower.segH > 2) {
              lower.yTop += segGap;
              lower.segH -= segGap;
            } else if (upper.segH > 2) {
              upper.segH -= segGap;
            }
          }

          return (
            <g
              key={bin.fullLabel + idx}
              style={{
                cursor: onSelectBin ? "pointer" : "crosshair",
                opacity: dimmed ? 0.3 : 1,
                transition: "opacity 0.1s ease",
              }}
              onClick={() => onSelectBin?.(bin, idx)}
              onMouseMove={(e) => {
                setHoverIdx(idx);
                const dayItems = effectiveSeries
                  .filter((s) => (bin.values[s.key] || 0) > 0)
                  .sort((a, b) => (bin.values[b.key] || 0) - (bin.values[a.key] || 0));
                const shownItems = dayItems.slice(0, 8);
                const hiddenItems = dayItems.slice(8);
                const hiddenSum = hiddenItems.reduce((acc, s) => acc + (bin.values[s.key] || 0), 0);

                setTip({
                  x: e.clientX,
                  y: e.clientY,
                  content: (
                    <div>
                      <div className="tip-head">
                        <span>{bin.fullLabel}</span>
                        <span className="num">{formatValue(curTotal)}</span>
                      </div>
                      {shownItems.map((s) => {
                        const v = bin.values[s.key] || 0;
                        const share = curTotal > 0 && effectiveSeries.length > 1 ? (v / curTotal) * 100 : null;
                        return (
                          <div className="tip-row" key={s.key}>
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                              <span
                                style={{
                                  width: 2.5,
                                  height: 9,
                                  borderRadius: 1,
                                  background: s.color,
                                  display: "inline-block",
                                }}
                              />
                              {s.label}
                            </span>
                            <span className="num" style={{ display: "inline-flex", gap: 6 }}>
                              <strong>{formatValue(v)}</strong>
                              {share !== null && (
                                <span style={{ color: "var(--muted)", fontSize: 11 }}>
                                  {share.toFixed(0)}%
                                </span>
                              )}
                            </span>
                          </div>
                        );
                      })}
                      {hiddenItems.length > 0 && (
                        <div className="tip-row" style={{ color: "var(--muted)" }}>
                          <span>其余 {hiddenItems.length} 个模型</span>
                          <span className="num">{formatValue(hiddenSum)}</span>
                        </div>
                      )}
                      {bin.extra && (
                        <div style={{ marginTop: 4, fontSize: 11, color: "var(--muted)" }}>
                          {bin.extra}
                        </div>
                      )}
                      {curTotal <= 0 && <div style={{ color: "var(--muted)" }}>无记录</div>}
                    </div>
                  ),
                });
              }}
            >
              <rect x={padL + stepW * idx} y={padT} width={stepW} height={plotH} fill="transparent" />
              {segs.map(({ s, yTop, segH }, si) => {
                const isTop = si === segs.length - 1;
                const r = isTop ? Math.min(1.5, segH / 2, barW / 2) : 0;
                const segOpacity = highlightSeriesKey
                  ? highlightSeriesKey === s.key
                    ? 1
                    : 0.22
                  : hoverOverflow
                    ? overflowKeySet.has(s.key)
                      ? 1
                      : 0.2
                    : 1;
                return (
                  <rect
                    key={s.key}
                    x={x}
                    y={yTop}
                    width={barW}
                    height={segH}
                    rx={r}
                    fill={s.color}
                    fillOpacity={segOpacity}
                  />
                );
              })}

              {showLabel && (
                <>
                  <line
                    x1={cx}
                    y1={padT + plotH}
                    x2={cx}
                    y2={padT + plotH + 4}
                    stroke="var(--line-strong)"
                    strokeWidth="1"
                  />
                  <text
                    x={Math.min(viewW - padR - 18, Math.max(padL + 18, cx))}
                    y={padT + plotH + 16}
                    textAnchor="middle"
                    fill={isHover ? "var(--ink)" : "var(--muted)"}
                    style={{
                      fontSize: 10.5,
                      fontFamily: "var(--sans)",
                      fontVariantNumeric: "tabular-nums",
                      fontWeight: isHover ? 600 : 400,
                    }}
                  >
                    {bin.label}
                  </text>
                </>
              )}
            </g>
          );
        })}
      </svg>

      <FloatingTooltip tip={tip} />
    </div>
  );
}
