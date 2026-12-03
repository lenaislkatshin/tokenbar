interface SparklineProps {
  values: number[];
  color: string;
  width?: number;
  height?: number;
}

export function Sparkline({
  values,
  color,
  width = 76,
  height = 22,
}: SparklineProps) {
  if (!values.length) return null;
  const max = Math.max(1e-9, ...values);
  const padY = 2.5;
  const usableH = height - padY * 2;
  const stepX = values.length > 1 ? width / (values.length - 1) : width;

  const pts = values.map((v, i) => [i * stepX, padY + usableH * (1 - v / max)] as const);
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
