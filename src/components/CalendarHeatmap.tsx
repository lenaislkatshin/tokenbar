import { useMemo, useState } from "react";
import { addDaysIso, weekdayFromIso } from "../utils/format";
import { FloatingTooltip, TooltipState } from "./Tooltip";

interface CalendarHeatmapProps {
  firstDay: string;
  dayCount: number;
  dailyValues: Map<number, number>;
  accentVar: string;
  formatValue: (v: number) => string;
  unitLabel: string;
  minDayIdx?: number;
}

export function CalendarHeatmap({
  firstDay,
  dayCount,
  dailyValues,
  accentVar,
  formatValue,
  unitLabel,
  minDayIdx = 0,
}: CalendarHeatmapProps) {
  const [tip, setTip] = useState<TooltipState | null>(null);

  const computed = useMemo(() => {
    if (!firstDay || dayCount <= 0) {
      return null;
    }

    const lastIdx = dayCount - 1;
    const lastIso = addDaysIso(firstDay, lastIdx);
    const lastDow = weekdayFromIso(lastIso);
    // 始终铺满至少 53 周（近 12 个月），起点对齐至周一，避免记录天数较少时日历左侧大片留白
    const gridStartOffset = Math.min(-weekdayFromIso(firstDay), lastIdx - lastDow - 52 * 7);
    const gridStartIso = addDaysIso(firstDay, gridStartOffset);
    const totalGridDays = lastIdx - gridStartOffset + 1;
    const cols = Math.floor((totalGridDays - 1) / 7) + 1;

    const positiveVals: number[] = [];
    let activeDays = 0;
    let peakDay = "";
    let peakVal = 0;
    let curStreak = 0;
    let bestStreak = 0;

    for (let i = 0; i < dayCount; i++) {
      const v = i >= minDayIdx ? dailyValues.get(i) || 0 : 0;
      if (v > 0) {
        positiveVals.push(v);
        activeDays++;
        curStreak++;
        if (curStreak > bestStreak) bestStreak = curStreak;
        if (v > peakVal) {
          peakVal = v;
          peakDay = addDaysIso(firstDay, i);
        }
      } else {
        curStreak = 0;
      }
    }

    positiveVals.sort((a, b) => a - b);
    const q = (p: number) =>
      positiveVals.length
        ? positiveVals[Math.min(positiveVals.length - 1, Math.floor(positiveVals.length * p))]
        : 0;
    const t1 = q(0.25);
    const t2 = q(0.55);
    const t3 = q(0.82);

    const levelOf = (v: number) => {
      if (v <= 0) return 0;
      if (v <= t1) return 1;
      if (v <= t2) return 2;
      if (v <= t3) return 3;
      return 4;
    };

    const monthLabels: { col: number; label: string }[] = [];
    for (let i = 0; i < totalGridDays; i++) {
      const iso = addDaysIso(firstDay, gridStartOffset + i);
      const dayOfMonth = Number(iso.slice(8, 10));
      const col = Math.floor(i / 7);
      const isStartMonth = i === 0 && dayOfMonth <= 14;
      const isMonthFirst = dayOfMonth === 1;
      if (!isStartMonth && !isMonthFirst) continue;
      if (!monthLabels.length || col - monthLabels[monthLabels.length - 1].col >= 3) {
        monthLabels.push({ col, label: `${Number(iso.slice(5, 7))}月` });
      }
    }

    return {
      gridStartOffset,
      gridStartIso,
      lastIso,
      totalGridDays,
      cols,
      levelOf,
      monthLabels,
      activeDays,
      peakDay,
      peakVal,
      bestStreak,
    };
  }, [firstDay, dayCount, dailyValues, minDayIdx]);

  if (!computed) {
    return <div style={{ color: "var(--muted)", fontSize: 12.5 }}>暂无记录</div>;
  }

  const cell = 12;
  const gap = 3;
  const step = cell + gap;
  const padL = 24;
  const padT = 18;
  const padR = 10;
  const svgW = padL + computed.cols * step + padR;
  const svgH = padT + 7 * step + 2;
  const fitFullWidth = computed.cols <= 54;

  const opacityByLevel = [0, 0.22, 0.45, 0.72, 1];
  const dayNames = ["一", "", "三", "", "五", "", "日"];

  return (
    <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) 176px", gap: 22, alignItems: "start" }}>
      <div style={{ overflowX: fitFullWidth ? "visible" : "auto", paddingBottom: 2, minWidth: 0 }} onMouseLeave={() => setTip(null)}>
        <svg
          viewBox={`0 0 ${svgW} ${svgH}`}
          width={fitFullWidth ? undefined : svgW}
          height={fitFullWidth ? undefined : svgH}
          style={{
            display: "block",
            width: fitFullWidth ? "100%" : `${svgW}px`,
            height: "auto",
          }}
        >
          {computed.monthLabels.map((m) => (
            <text
              key={`${m.col}-${m.label}`}
              x={padL + m.col * step}
              y={11}
              fill="var(--muted)"
              style={{ fontSize: 10, fontFamily: "var(--sans)" }}
            >
              {m.label}
            </text>
          ))}
          {dayNames.map((lbl, r) =>
            lbl ? (
              <text
                key={r}
                x={padL - 7}
                y={padT + r * step + cell / 2}
                textAnchor="end"
                dominantBaseline="middle"
                fill="var(--muted)"
                style={{ fontSize: 10 }}
              >
                {lbl}
              </text>
            ) : null
          )}
          {Array.from({ length: computed.totalGridDays }, (_, i) => {
            const offset = computed.gridStartOffset + i;
            const col = Math.floor(i / 7);
            const row = i % 7;
            const hasRecord = offset >= 0;
            const inRange = offset >= minDayIdx;
            const rawVal = hasRecord ? dailyValues.get(offset) || 0 : 0;
            const val = inRange ? rawVal : 0;
            const lvl = computed.levelOf(val);
            const dimHistory = !inRange && rawVal > 0;
            const iso = addDaysIso(firstDay, offset);

            let fill = "var(--surface-2)";
            let opacity = 1;
            if (lvl > 0) {
              fill = accentVar;
              opacity = opacityByLevel[lvl];
            } else if (dimHistory) {
              fill = accentVar;
              opacity = 0.14;
            } else if (minDayIdx > 0 && !inRange) {
              opacity = 0.5;
            }

            return (
              <rect
                key={offset}
                x={padL + col * step}
                y={padT + row * step}
                width={cell}
                height={cell}
                rx={2}
                fill={fill}
                opacity={opacity}
                style={{ cursor: "pointer" }}
                onMouseMove={(e) =>
                  setTip({
                    x: e.clientX,
                    y: e.clientY,
                    content: (
                      <div>
                        <div className="tip-head">
                          <span>{iso}</span>
                          <span className="num">{formatValue(rawVal)}</span>
                        </div>
                        <div style={{ color: "var(--muted)", fontSize: 11 }}>
                          {!hasRecord
                            ? "此时段无记录"
                            : !inRange
                              ? `${unitLabel}（当前范围外）`
                              : unitLabel}
                        </div>
                      </div>
                    ),
                  })
                }
              />
            );
          })}
        </svg>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            marginTop: 8,
            fontSize: 10.5,
            color: "var(--muted)",
          }}
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
            <span>少</span>
            {[0, 1, 2, 3, 4].map((lv) => (
              <span
                key={lv}
                style={{
                  width: 9,
                  height: 9,
                  borderRadius: 1.5,
                  background: lv === 0 ? "var(--surface-2)" : accentVar,
                  opacity: lv === 0 ? 1 : opacityByLevel[lv],
                }}
              />
            ))}
            <span>多</span>
          </span>
          <span className="num">
            {computed.gridStartIso} – {computed.lastIso}
          </span>
        </div>
      </div>

      <div
        style={{
          borderLeft: "1px solid var(--line)",
          paddingLeft: 18,
          display: "flex",
          flexDirection: "column",
          gap: 10,
        }}
      >
        <div>
          <div style={{ fontSize: 11.5, color: "var(--muted)" }}>活跃天数</div>
          <div className="num" style={{ fontFamily: "var(--display)", fontSize: 16.5, fontWeight: 600, letterSpacing: "-0.02em", marginTop: 1 }}>
            {computed.activeDays}
            <span style={{ fontSize: 11.5, fontWeight: 400, color: "var(--muted)", marginLeft: 4 }}>
              / {Math.max(1, dayCount - minDayIdx)}
            </span>
          </div>
        </div>
        <div>
          <div style={{ fontSize: 11.5, color: "var(--muted)" }}>最长连续</div>
          <div className="num" style={{ fontFamily: "var(--display)", fontSize: 16.5, fontWeight: 600, letterSpacing: "-0.02em", marginTop: 1 }}>
            {computed.bestStreak} 天
          </div>
        </div>
        <div>
          <div style={{ fontSize: 11.5, color: "var(--muted)" }}>单日峰值</div>
          <div className="num" style={{ fontFamily: "var(--display)", fontSize: 16, fontWeight: 600, letterSpacing: "-0.02em", marginTop: 1 }}>
            {computed.peakVal > 0 ? formatValue(computed.peakVal) : "—"}
          </div>
          {computed.peakDay && (
            <div className="num" style={{ fontSize: 11, color: "var(--muted)", marginTop: 1 }}>
              {computed.peakDay}
            </div>
          )}
        </div>
      </div>

      <FloatingTooltip tip={tip} />
    </div>
  );
}
