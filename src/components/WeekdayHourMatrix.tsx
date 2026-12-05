import { useState } from "react";
import { WEEKDAY_LABELS } from "../utils/format";
import { FloatingTooltip, TooltipState } from "./Tooltip";

interface WeekdayHourMatrixProps {
  grid: number[][];
  accentVar: string;
  formatValue: (v: number) => string;
  formatRowTotal?: (v: number) => string;
}

export function WeekdayHourMatrix({
  grid,
  accentVar,
  formatValue,
  formatRowTotal,
}: WeekdayHourMatrixProps) {
  const [tip, setTip] = useState<TooltipState | null>(null);

  let maxV = 0;
  let peakW = 0;
  let peakH = 0;
  const rowTotals: number[] = Array(7).fill(0);
  let grandTotal = 0;
  for (let w = 0; w < 7; w++) {
    let rowSum = 0;
    for (let h = 0; h < 24; h++) {
      const v = grid[w]?.[h] || 0;
      rowSum += v;
      if (v > maxV) {
        maxV = v;
        peakW = w;
        peakH = h;
      }
    }
    rowTotals[w] = rowSum;
    grandTotal += rowSum;
  }

  let busiestW = 0;
  for (let w = 1; w < 7; w++) {
    if (rowTotals[w] > rowTotals[busiestW]) busiestW = w;
  }
  const busiestShare = grandTotal > 0 ? (rowTotals[busiestW] / grandTotal) * 100 : 0;

  const fmtRow = formatRowTotal || formatValue;
  const cellW = 13.5;
  const cellH = 16.5;
  const gap = 3;
  const padL = 28;
  const padT = 16;
  const gridRight = padL + 24 * (cellW + gap) - gap;
  const padR = 46;
  const svgW = gridRight + padR;
  const svgH = padT + 7 * (cellH + gap) - gap + 2;

  return (
    <div onMouseLeave={() => setTip(null)}>
      <div style={{ overflowX: "auto" }}>
        <svg
          viewBox={`0 0 ${svgW} ${svgH}`}
          style={{ width: "100%", height: "auto", display: "block" }}
        >
          {[0, 3, 6, 9, 12, 15, 18, 21].map((hr) => (
            <text
              key={hr}
              x={padL + hr * (cellW + gap) + cellW / 2}
              y={10}
              textAnchor="middle"
              fill="var(--muted)"
              style={{
                fontSize: 10,
                fontFamily: "var(--sans)",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {String(hr).padStart(2, "0")}
            </text>
          ))}
          <text
            x={svgW}
            y={10}
            textAnchor="end"
            fill="var(--muted)"
            style={{ fontSize: 9.5, fontFamily: "var(--sans)" }}
          >
            合计
          </text>
          {WEEKDAY_LABELS.map((dayLbl, w) => {
            const rowSum = rowTotals[w];
            const isBusiest = rowSum > 0 && w === busiestW;
            return (
              <g key={dayLbl}>
                <text
                  x={padL - 7}
                  y={padT + w * (cellH + gap) + cellH / 2}
                  textAnchor="end"
                  dominantBaseline="middle"
                  fill={isBusiest ? "var(--ink)" : "var(--muted)"}
                  style={{ fontSize: 10, fontWeight: isBusiest ? 500 : 400 }}
                >
                  {dayLbl}
                </text>
                {Array.from({ length: 24 }, (_, h) => {
                  const v = grid[w]?.[h] || 0;
                  const ratio = maxV > 0 ? v / maxV : 0;
                  const op = v <= 0 ? 1 : 0.14 + Math.pow(ratio, 0.72) * 0.86;
                  return (
                    <rect
                      key={h}
                      className="hm-cell"
                      x={padL + h * (cellW + gap)}
                      y={padT + w * (cellH + gap)}
                      width={cellW}
                      height={cellH}
                      rx={2}
                      fill={v <= 0 ? "var(--surface-2)" : accentVar}
                      opacity={op}
                      style={{ cursor: "pointer" }}
                      onMouseMove={(e) =>
                        setTip({
                          x: e.clientX,
                          y: e.clientY,
                          content: (
                            <div>
                              <div className="tip-head">
                                <span>
                                  {dayLbl} {String(h).padStart(2, "0")}:00–
                                  {String(h).padStart(2, "0")}:59
                                </span>
                              </div>
                              <div className="tip-row">
                                <span>该时段</span>
                                <strong className="num">{formatValue(v)}</strong>
                              </div>
                              <div className="tip-row">
                                <span>{dayLbl}合计</span>
                                <span className="num">{formatValue(rowSum)}</span>
                              </div>
                            </div>
                          ),
                        })
                      }
                    />
                  );
                })}
                <text
                  x={svgW}
                  y={padT + w * (cellH + gap) + cellH / 2}
                  textAnchor="end"
                  dominantBaseline="middle"
                  fill={isBusiest ? "var(--ink)" : "var(--muted)"}
                  style={{
                    fontSize: 9.5,
                    fontFamily: "var(--sans)",
                    fontVariantNumeric: "tabular-nums",
                    fontWeight: isBusiest ? 600 : 400,
                  }}
                >
                  {rowSum > 0 ? fmtRow(rowSum) : "—"}
                </text>
              </g>
            );
          })}
        </svg>
      </div>
      {maxV > 0 && (
        <div
          style={{
            marginTop: 8,
            fontSize: 11.5,
            color: "var(--muted)",
            display: "flex",
            justifyContent: "space-between",
            gap: 10,
          }}
        >
          <span className="num">
            峰值：{WEEKDAY_LABELS[peakW]} {String(peakH).padStart(2, "0")}:00 · {formatValue(maxV)}
          </span>
          <span className="num" style={{ color: "var(--ink-2)" }}>
            最忙 {WEEKDAY_LABELS[busiestW]} ({busiestShare.toFixed(0)}%)
          </span>
        </div>
      )}
      <FloatingTooltip tip={tip} />
    </div>
  );
}
