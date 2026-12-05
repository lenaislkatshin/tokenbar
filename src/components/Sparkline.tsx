interface SparklineProps {
  values: number[];
  color: string;
  width?: number;
  height?: number;
}

export function Sparkline({ values, color, width = 76, height = 22 }: SparklineProps) {
  if (!values.length) return null;
  const rawMax = Math.max(0, ...values);
  const padX = 2;
  const padY = 2.5;
  const usableW = Math.max(1, width - padX * 2);
  const usableH = height - padY * 2;
  const baseY = padY + usableH;

  // 窗口内全为 0 时渲染克制虚线基线，避免带末端实心点的平线被误读为稳定消耗
  if (rawMax <= 0) {
    return (
      <svg
        width={width}
        height={height}
        viewBox={`0 0 ${width} ${height}`}
        style={{ overflow: "visible", flexShrink: 0 }}
      >
        <line
          x1={padX}
          y1={baseY}
          x2={width - padX}
          y2={baseY}
          stroke="var(--line-strong)"
          strokeWidth="1"
          strokeDasharray="2 2.5"
          opacity="0.72"
        />
      </svg>
    );
  }

  const stepX = values.length > 1 ? usableW / (values.length - 1) : usableW;

  const pts = values.map(
    (v, i) =>
      [
        values.length === 1 ? width - padX : padX + i * stepX,
        padY + usableH * (1 - v / rawMax),
      ] as const
  );
  const linePath = pts
    .map(([x, y], i) => `${i === 0 ? "M" : "L"}${x.toFixed(1)},${y.toFixed(1)}`)
    .join(" ");
  const last = pts[pts.length - 1];

  return (
    <svg
      width={width}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      style={{ overflow: "visible", flexShrink: 0 }}
    >
      <path
        d={linePath}
        fill="none"
        stroke={color}
        strokeWidth="1.35"
        strokeLinecap="round"
        strokeLinejoin="round"
        opacity="0.88"
      />
      {last && <circle cx={last[0]} cy={last[1]} r="2" fill={color} />}
    </svg>
  );
}
