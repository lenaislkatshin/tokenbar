import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";
import {
  AxisScaleMode,
  buildNiceAxisTicks,
  resolveActiveSeriesKeys,
  toggleSeriesSelection,
} from "../utils/format";
import { BrandGlyph, BrandLogo } from "./PlatformLogo";
import { FloatingTooltip, TooltipState, useTip } from "./Tooltip";

export interface ChartSeriesDef {
  key: string;
  label: string;
  color: string;
  glyph?: BrandGlyph;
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
  axisMode?: AxisScaleMode;
  height?: number;
  viewWidth?: number;
  maxLegendItems?: number;
  maxVisibleBins?: number;
  panMode?: "arrows" | "scrollbar";
  trimEmptyEdges?: boolean;
  hideEmptyBins?: boolean;
  emptyText?: string;
  showLegend?: boolean;
  seriesNoun?: string;
  onSelectBin?: (bin: ChartBin, idx: number) => void;
}

export function StackedBarChart({
  bins,
  series,
  formatAxis,
  formatValue,
  axisMode = "number",
  height = 236,
  viewWidth = 900,
  maxLegendItems = 5,
  maxVisibleBins = 180,
  panMode = "arrows",
  trimEmptyEdges = true,
  hideEmptyBins = false,
  emptyText = "当前范围暂无记录",
  showLegend = false,
  seriesNoun = "系列",
  onSelectBin,
}: StackedBarChartProps) {
  const [hoverIdx, setHoverIdx] = useState(-1);
  const [hoverSeries, setHoverSeries] = useState<string | null>(null);
  const [selectedSeries, setSelectedSeries] = useState<string[]>([]);
  const [tip, setTip] = useState<TooltipState | null>(null);
  const uiTip = useTip();
  const [dragging, setDragging] = useState(false);
  const [draggingBar, setDraggingBar] = useState(false);

  const containerRef = useRef<HTMLDivElement | null>(null);
  const trackRef = useRef<HTMLDivElement | null>(null);
  const wheelAccRef = useRef(0);
  const dragRef = useRef<{ startX: number; startPan: number; moved: boolean } | null>(null);
  const barDragRef = useRef<{ startX: number; startPos: number; travelPx: number } | null>(null);

  const nonZeroSeries = useMemo(() => {
    const totals = new Map<string, number>();
    for (const b of bins) {
      for (const s of series) {
        totals.set(s.key, (totals.get(s.key) || 0) + (b.values[s.key] || 0));
      }
    }
    return series.filter((s) => (totals.get(s.key) || 0) > 0);
  }, [series, bins]);

  const availableKeys = useMemo(() => nonZeroSeries.map((s) => s.key), [nonZeroSeries]);
  const hasMultiSeries = availableKeys.length > 1;
  const [prevHasMulti, setPrevHasMulti] = useState(hasMultiSeries);
  if (hasMultiSeries !== prevHasMulti) {
    setPrevHasMulti(hasMultiSeries);
    if (!hasMultiSeries && selectedSeries.length > 0) {
      setSelectedSeries([]);
    }
  }

  const activeSet = useMemo(
    () => resolveActiveSeriesKeys(selectedSeries, availableKeys),
    [selectedSeries, availableKeys]
  );

  const effectiveSeries = useMemo(
    () => (activeSet ? series.filter((s) => activeSet.has(s.key)) : series),
    [series, activeSet]
  );

  const binTotalOf = useCallback(
    (bin: ChartBin) => {
      if (!activeSet) return bin.total;
      let sum = 0;
      for (const key of activeSet) {
        sum += bin.values[key] || 0;
      }
      return sum;
    },
    [activeSet]
  );

  // 支持按需隐藏所有零值周期，或在保留中间空日期时裁掉首尾大段空白，让有效趋势自然铺满
  const { displayBins, origIndices } = useMemo(() => {
    if (bins.length === 0) return { displayBins: bins, origIndices: [] as number[] };
    if (hideEmptyBins) {
      const kept: ChartBin[] = [];
      const indices: number[] = [];
      for (let i = 0; i < bins.length; i++) {
        if (binTotalOf(bins[i]) > 0) {
          kept.push(bins[i]);
          indices.push(i);
        }
      }
      return { displayBins: kept, origIndices: indices };
    }
    if (!trimEmptyEdges) {
      return { displayBins: bins, origIndices: bins.map((_, i) => i) };
    }
    let first = -1;
    let last = -1;
    for (let i = 0; i < bins.length; i++) {
      if (binTotalOf(bins[i]) > 0) {
        if (first === -1) first = i;
        last = i;
      }
    }
    if (first === -1) return { displayBins: bins, origIndices: bins.map((_, i) => i) };
    const trailingEmpty = bins.length - 1 - last;
    const end = activeSet !== null || trailingEmpty > 7 ? last + 1 : bins.length;
    const sliced = first === 0 && end === bins.length ? bins : bins.slice(first, end);
    return {
      displayBins: sliced,
      origIndices: sliced.map((_, i) => first + i),
    };
  }, [bins, binTotalOf, activeSet, trimEmptyEdges, hideEmptyBins]);

  const totalBins = displayBins.length;
  const windowSize = maxVisibleBins > 0 && totalBins > maxVisibleBins ? maxVisibleBins : totalBins;
  const isWindowed = totalBins > windowSize;
  const maxPan = Math.max(0, totalBins - windowSize);
  const rangeSig = `${totalBins}:${displayBins[0]?.fullLabel ?? ""}:${displayBins[totalBins - 1]?.fullLabel ?? ""}`;

  const [panState, setPanState] = useState<{ sig: string; offset: number }>({
    sig: rangeSig,
    offset: 0,
  });
  const panFromEnd = panState.sig === rangeSig ? Math.min(maxPan, Math.max(0, panState.offset)) : 0;

  const setPan = useCallback(
    (updater: number | ((cur: number) => number)) => {
      setPanState((prev) => {
        const cur = prev.sig === rangeSig ? Math.min(maxPan, Math.max(0, prev.offset)) : 0;
        const raw = typeof updater === "function" ? updater(cur) : updater;
        const clamped = Math.min(maxPan, Math.max(0, Math.round(raw)));
        if (prev.sig === rangeSig && clamped === cur) return prev;
        return { sig: rangeSig, offset: clamped };
      });
    },
    [rangeSig, maxPan]
  );

  const startIdx = Math.max(0, totalBins - windowSize - panFromEnd);
  const visibleBins = useMemo(
    () => (isWindowed ? displayBins.slice(startIdx, startIdx + windowSize) : displayBins),
    [isWindowed, displayBins, startIdx, windowSize]
  );

  // 超出视口上限时挂载非 passive 滚轮监听，拦截横向滑动用于平移时间窗，不影响页面纵向滚动
  useEffect(() => {
    const el = containerRef.current;
    if (!el || !isWindowed) return;
    wheelAccRef.current = 0;

    const onWheel = (e: WheelEvent) => {
      const dx = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.shiftKey ? e.deltaY : 0;
      if (dx === 0) return;
      e.preventDefault();
      wheelAccRef.current += dx;
      const plotPx = Math.max(200, el.clientWidth - 56);
      const pxPerBin = Math.max(3, plotPx / windowSize);
      const stepBins = Math.trunc(wheelAccRef.current / pxPerBin);
      if (stepBins !== 0) {
        wheelAccRef.current -= stepBins * pxPerBin;
        setHoverIdx(-1);
        setTip(null);
        setPan((cur) => cur - stepBins);
      }
    };

    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [isWindowed, windowSize, setPan]);

  const { max: maxV, ticks } = useMemo(() => {
    const rawMax = visibleBins.reduce((acc, b) => Math.max(acc, binTotalOf(b)), 0);
    return buildNiceAxisTicks(rawMax, axisMode);
  }, [visibleBins, binTotalOf, axisMode]);

  const legendSeries = useMemo(() => {
    if (!showLegend || nonZeroSeries.length <= 1) return [];
    return nonZeroSeries;
  }, [showLegend, nonZeroSeries]);

  // 仅保留前 maxLegendItems 个主力图例，单行固定展示不展开，保证左右面板底线对齐
  const visibleLegend = useMemo(() => {
    if (maxLegendItems > 0 && legendSeries.length > maxLegendItems) {
      return legendSeries.slice(0, maxLegendItems);
    }
    return legendSeries;
  }, [legendSeries, maxLegendItems]);

  const panStep = Math.max(15, Math.round(windowSize / 3));
  const canPanOlder = panFromEnd < maxPan;
  const canPanNewer = panFromEnd > 0;
  const visibleSpanText =
    isWindowed && visibleBins.length > 0
      ? `${visibleBins[0].fullLabel} – ${visibleBins[visibleBins.length - 1].fullLabel}`
      : "";

  const renderLegend = () => {
    if (visibleLegend.length === 0 && !isWindowed) return null;
    return (
      <div className="chart-legend" aria-label={`图例（点击多选组合${seriesNoun}）`}>
        <div className="chart-legend-items">
          {visibleLegend.map((s) => {
            const isSelected = activeSet !== null && activeSet.has(s.key);
            const isDimmed =
              (activeSet !== null && !isSelected) ||
              (activeSet === null && hoverSeries !== null && hoverSeries !== s.key);
            const tipTitle =
              activeSet === null
                ? `点击仅看 ${s.label}，可继续多选组合（Option+点击隐藏该项）`
                : isSelected
                  ? `点击取消 ${s.label}`
                  : `点击加入 ${s.label}`;
            return (
              <button
                key={s.key}
                type="button"
                aria-pressed={isSelected}
                className={`legend-item ${isSelected ? "focused" : ""} ${isDimmed ? "dimmed" : ""}`}
                onMouseEnter={(e) => {
                  setHoverSeries(s.key);
                  uiTip.show(e.currentTarget, tipTitle);
                }}
                onMouseLeave={() => {
                  setHoverSeries(null);
                  uiTip.hide();
                }}
                onClick={(e) =>
                  setSelectedSeries((prev) =>
                    toggleSeriesSelection(prev, availableKeys, s.key, e.altKey)
                  )
                }
              >
                {s.glyph ? (
                  <BrandLogo glyph={s.glyph} size={11} color={s.color} />
                ) : (
                  <span className="swatch-sq" style={{ background: s.color }} />
                )}
                <span>{s.label}</span>
              </button>
            );
          })}
        </div>
        {(activeSet !== null || isWindowed) && (
          <div className="chart-legend-right">
            {activeSet !== null && (
              <button
                type="button"
                className="legend-reset"
                onClick={() => setSelectedSeries([])}
                {...uiTip.bind(`恢复显示全部${seriesNoun}`)}
              >
                全部
              </button>
            )}
            {isWindowed && panMode === "arrows" && (
              <div className="chart-pan-nav">
                <button
                  type="button"
                  className="chart-pan-btn"
                  disabled={!canPanOlder}
                  onClick={() => setPan((cur) => cur + panStep)}
                  {...uiTip.bind("更早日期（支持左右滑动）")}
                  aria-label="更早日期"
                >
                  <ChevronLeft size={13} />
                </button>
                <button
                  type="button"
                  className="chart-pan-btn"
                  disabled={!canPanNewer}
                  onClick={() => setPan((cur) => cur - panStep)}
                  {...uiTip.bind("更近日期（支持左右滑动）")}
                  aria-label="更近日期"
                >
                  <ChevronRight size={13} />
                </button>
              </div>
            )}
            {isWindowed && panMode === "scrollbar" && visibleSpanText && (
              <span
                className="num"
                style={{ fontSize: 11, color: "var(--muted-data)", flexShrink: 0 }}
              >
                {visibleSpanText}
              </span>
            )}
          </div>
        )}
      </div>
    );
  };

  const hasAnyData = useMemo(() => bins.some((b) => binTotalOf(b) > 0), [bins, binTotalOf]);

  if (!bins.length || !hasAnyData) {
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
            fontSize: 13,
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
  const padL = 50;
  const padR = 0;
  const padT = 10;
  const padB = 26;
  const plotW = viewW - padL - padR;
  const plotH = viewH - padT - padB;

  const stepW = plotW / visibleBins.length;
  // 按步进比例自适应柱宽，避免天数较多时硬性最小像素导致相邻柱互相重叠
  const barW = Math.min(24, Math.max(0.6, stepW * 0.64));
  const maxLabels = viewW <= 640 ? 7 : 10;
  const stride = Math.max(1, Math.ceil(visibleBins.length / maxLabels));
  const highlightSeriesKey =
    hoverSeries && (!activeSet || activeSet.has(hoverSeries)) ? hoverSeries : null;
  const safeMaxV = maxV > 0 ? maxV : 1;

  const handlePointerDown = (e: React.PointerEvent<SVGSVGElement>) => {
    if (!isWindowed || e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    dragRef.current = { startX: e.clientX, startPan: panFromEnd, moved: false };
  };

  const handlePointerMove = (e: React.PointerEvent<SVGSVGElement>) => {
    const drag = dragRef.current;
    if (!drag) return;
    const dx = e.clientX - drag.startX;
    if (!drag.moved && Math.abs(dx) < 3) return;
    if (!drag.moved) {
      drag.moved = true;
      setDragging(true);
      setHoverIdx(-1);
      setTip(null);
    }
    const plotPx = Math.max(200, (containerRef.current?.clientWidth || viewW) - 56);
    const pxPerBin = Math.max(2.5, plotPx / windowSize);
    setPan(drag.startPan + Math.round(dx / pxPerBin));
  };

  const handlePointerEnd = () => {
    if (dragRef.current?.moved) setDragging(false);
    dragRef.current = null;
  };

  const thumbPct = Math.min(100, Math.max(8, (windowSize / Math.max(1, totalBins)) * 100));
  const scrollPos = isWindowed ? (maxPan - panFromEnd) / maxPan : 1;
  const thumbLeftPct = scrollPos * (100 - thumbPct);

  const handleTrackPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isWindowed || e.button !== 0 || !trackRef.current) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    const rect = trackRef.current.getBoundingClientRect();
    const thumbPx = rect.width * (thumbPct / 100);
    const travelPx = Math.max(1, rect.width - thumbPx);
    const thumbStartX = rect.left + scrollPos * travelPx;
    const hitThumb = e.clientX >= thumbStartX && e.clientX <= thumbStartX + thumbPx;

    let basePos = scrollPos;
    if (!hitThumb) {
      const targetLeft = e.clientX - rect.left - thumbPx / 2;
      basePos = Math.min(1, Math.max(0, targetLeft / travelPx));
      setPan(Math.round((1 - basePos) * maxPan));
    }
    barDragRef.current = { startX: e.clientX, startPos: basePos, travelPx };
    setDraggingBar(true);
    setHoverIdx(-1);
    setTip(null);
  };

  const handleTrackPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = barDragRef.current;
    if (!drag) return;
    const nextPos = Math.min(
      1,
      Math.max(0, drag.startPos + (e.clientX - drag.startX) / drag.travelPx)
    );
    setPan(Math.round((1 - nextPos) * maxPan));
  };

  const handleTrackPointerEnd = () => {
    barDragRef.current = null;
    setDraggingBar(false);
  };

  return (
    <div
      ref={containerRef}
      style={{ position: "relative", width: "100%" }}
      onMouseLeave={() => {
        setHoverIdx(-1);
        setTip(null);
      }}
    >
      {renderLegend()}

      <svg
        viewBox={`0 0 ${viewW} ${viewH}`}
        style={{
          width: "100%",
          height: "auto",
          display: "block",
          cursor: dragging ? "grabbing" : undefined,
        }}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerEnd}
        onPointerCancel={handlePointerEnd}
      >
        {/* Y 轴刻线 */}
        {ticks.map((tickVal, ti) => {
          const r = maxV > 0 ? tickVal / maxV : 0;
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
                fill="var(--muted-data)"
                style={{
                  fontSize: 11,
                  fontFamily: "var(--sans)",
                  fontVariantNumeric: "tabular-nums",
                }}
              >
                {maxV > 0 || ti === 0 ? formatAxis(tickVal) : ""}
              </text>
            </g>
          );
        })}

        {/* 精密垂直十字准星线 */}
        {hoverIdx >= 0 && hoverIdx < visibleBins.length && (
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
        {visibleBins.map((bin, idx) => {
          const cx = padL + stepW * (idx + 0.5);
          const x = cx - barW / 2;
          let curY = padT + plotH;
          const isHover = hoverIdx === idx;
          const dimmed = hoverIdx >= 0 && !isHover;
          const nonZero = effectiveSeries.filter((s) => (bin.values[s.key] || 0) > 0);
          const isLast = idx === visibleBins.length - 1;
          const tooCloseToLast =
            !isLast && stride > 1 && visibleBins.length - 1 - idx < Math.ceil(stride * 0.65);
          const showLabel = isLast || (idx % stride === 0 && !tooCloseToLast);
          const curTotal = binTotalOf(bin);

          const segs = nonZero.map((s) => {
            const val = bin.values[s.key] || 0;
            const rawH = Math.max(1.5, (val / safeMaxV) * plotH);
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
                cursor: dragging ? "grabbing" : onSelectBin ? "pointer" : "crosshair",
                opacity: dimmed ? 0.3 : 1,
                transition: "opacity 0.16s var(--ease-out)",
              }}
              onClick={() => {
                if (!dragRef.current?.moved) {
                  onSelectBin?.(bin, origIndices[startIdx + idx] ?? startIdx + idx);
                }
              }}
              onMouseMove={(e) => {
                if (dragRef.current?.moved) return;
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
                        const share =
                          curTotal > 0 && effectiveSeries.length > 1 ? (v / curTotal) * 100 : null;
                        return (
                          <div className="tip-row" key={s.key}>
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                              {s.glyph ? (
                                <BrandLogo glyph={s.glyph} size={11} color={s.color} />
                              ) : (
                                <span className="swatch-sq" style={{ background: s.color }} />
                              )}
                              {s.label}
                            </span>
                            <span className="num" style={{ display: "inline-flex", gap: 6 }}>
                              <strong>{formatValue(v)}</strong>
                              {share !== null && (
                                <span style={{ color: "var(--muted-data)", fontSize: 12 }}>
                                  {share.toFixed(0)}%
                                </span>
                              )}
                            </span>
                          </div>
                        );
                      })}
                      {hiddenItems.length > 0 && (
                        <div className="tip-row" style={{ color: "var(--muted)" }}>
                          <span>
                            其余 {hiddenItems.length} 个{seriesNoun}
                          </span>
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
              <rect
                x={padL + stepW * idx}
                y={padT}
                width={stepW}
                height={plotH}
                fill="transparent"
              />
              {segs.map(({ s, yTop, segH }, si) => {
                const isTop = si === segs.length - 1;
                const r = isTop ? Math.min(1.5, segH / 2, barW / 2) : 0;
                const segOpacity = highlightSeriesKey
                  ? highlightSeriesKey === s.key
                    ? 1
                    : 0.22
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
                    style={{ transition: "fill-opacity 0.18s var(--ease-out)" }}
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
                    x={
                      isLast && cx + 16 > viewW
                        ? viewW
                        : Math.min(viewW - 18, Math.max(padL + 18, cx))
                    }
                    y={padT + plotH + 16}
                    textAnchor={isLast && cx + 16 > viewW ? "end" : "middle"}
                    fill={isHover ? "var(--ink)" : "var(--muted-data)"}
                    style={{
                      fontSize: 11,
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

      {isWindowed && panMode === "scrollbar" && (
        <div
          className="timeline-scroll-wrap"
          style={{
            paddingLeft: `${(padL / viewW) * 100}%`,
            paddingRight: `${(padR / viewW) * 100}%`,
          }}
        >
          <div
            ref={trackRef}
            className={`timeline-scroll-track scrollable ${draggingBar ? "dragging" : ""}`}
            role="slider"
            aria-label="时间轴滚动条"
            aria-valuemin={0}
            aria-valuemax={maxPan}
            aria-valuenow={maxPan - panFromEnd}
            onPointerDown={handleTrackPointerDown}
            onPointerMove={handleTrackPointerMove}
            onPointerUp={handleTrackPointerEnd}
            onPointerCancel={handleTrackPointerEnd}
          >
            <div
              className="timeline-scroll-thumb"
              style={{
                width: `${thumbPct}%`,
                left: `${thumbLeftPct}%`,
              }}
            />
          </div>
        </div>
      )}

      <FloatingTooltip tip={tip} />
    </div>
  );
}
