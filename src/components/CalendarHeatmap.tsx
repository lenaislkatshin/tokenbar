import { useMemo, useState } from "react";
import { addDaysIso, weekdayFromIso } from "../utils/format";
import { FloatingTooltip, TooltipState } from "./Tooltip";

interface CalendarHeatmapProps {
  title?: string;
  firstDay: string;
  dayCount: number;
  dailyValues: Map<number, number>;
  accentVar: string;
  formatValue: (v: number) => string;
  minDayIdx?: number;
}

export function CalendarHeatmap({
  title = "活动日历",
  firstDay,
  dayCount,
  dailyValues,
  accentVar,
  formatValue,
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
    return (
      <div>
        <div className="band-head">
          <h2 className="band-title">{title}</h2>
        </div>
        <div style={{ color: "var(--muted)", fontSize: 12.5 }}>暂无记录</div>
      </div>
    );
  }

  // 全宽布局下按 ~1030px 基准校准 viewBox，保证 1000–1120px 窗口内字号与方块比例接近 1:1
  const cell = 15;
  const gap = 4;
  const step = cell + gap;
  const padL = 22;
  const padT = 19;
  const padR = 2;
  const gridRight = padL + computed.cols * step - gap;
  const svgW = gridRight + padR;
  const svgH = padT + 7 * step - gap + 2;
  const fitFullWidth = computed.cols <= 54;
  const totalRangeDays = Math.max(1, dayCount - minDayIdx);
  const peakDateShort =
    computed.peakDay && computed.peakDay.slice(0, 4) === computed.lastIso.slice(0, 4)
      ? computed.peakDay.slice(5)
      : computed.peakDay;

  const opacityByLevel = [0, 0.22, 0.45, 0.72, 1];
  const dayNames = ["一", "", "三", "", "五", "", "日"];

  return (
    <div>
      <div className="band-head">
        <h2 className="band-title">{title}</h2>
        <div
          className="num"
          style={{
            display: "flex",
            alignItems: "baseline",
            flexWrap: "wrap",
            gap: "4px 20px",
            fontSize: 12,
            color: "var(--muted)",
          }}
        >
          <span>
            活跃{" "}
            <strong style={{ color: "var(--ink)", fontWeight: 600 }}>{computed.activeDays}</strong>{" "}
            / {totalRangeDays} 天
          </span>
          <span>
            最长连续{" "}
            <strong style={{ color: "var(--ink)", fontWeight: 600 }}>
              {computed.bestStreak} 天
            </strong>
          </span>
          <span title={computed.peakDay || undefined}>
            单日峰值{" "}
            <strong style={{ color: "var(--ink)", fontWeight: 600 }}>
              {computed.peakVal > 0 ? formatValue(computed.peakVal) : "—"}
            </strong>
            {computed.peakVal > 0 && peakDateShort && (
              <span style={{ fontSize: 11, marginLeft: 5 }}>{peakDateShort}</span>
            )}
          </span>
        </div>
      </div>

      <div
        style={{ overflowX: fitFullWidth ? "visible" : "auto", paddingBottom: 2, minWidth: 0 }}
        onMouseLeave={() => setTip(null)}
      >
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
          {computed.monthLabels.map((m) => {
            const rawX = padL + m.col * step;
            const nearRight = rawX + 26 > gridRight;
            return (
              <text
                key={`${m.col}-${m.label}`}
                x={nearRight ? gridRight : rawX}
                y={11}
                textAnchor={nearRight ? "end" : "start"}
                fill="var(--muted)"
                style={{ fontSize: 10.5, fontFamily: "var(--sans)" }}
              >
                {m.label}
              </text>
            );
          })}
          {dayNames.map((lbl, r) =>
            lbl ? (
              <text
                key={r}
                x={padL - 8}
                y={padT + r * step + cell / 2}
                textAnchor="end"
                dominantBaseline="middle"
                fill="var(--muted)"
                style={{ fontSize: 10.5 }}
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
                className="hm-cell"
                x={padL + col * step}
                y={padT + row * step}
                width={cell}
                height={cell}
                rx={2.5}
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
                        {(!hasRecord || !inRange) && (
                          <div style={{ color: "var(--muted)", fontSize: 11 }}>
                            {!hasRecord ? "无记录" : "当前范围外"}
                          </div>
                        )}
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
            marginTop: 9,
            fontSize: 11,
            color: "var(--muted)",
          }}
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
            <span>少</span>
            {[0, 1, 2, 3, 4].map((lv) => (
              <span
                key={lv}
                style={{
                  width: 10,
                  height: 10,
                  borderRadius: 2,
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

      <FloatingTooltip tip={tip} />
    </div>
  );
}
